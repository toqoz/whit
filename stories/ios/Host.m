// Streams one component from a booted Simulator and sends touches back.
// Private Simulator interfaces stay in this development-only Mac process.
#import <AppKit/AppKit.h>
#import <IOSurface/IOSurface.h>
#import <dlfcn.h>
#import <xpc/xpc.h>

@protocol Port
- (id)descriptor;
@end
@protocol Display
- (id)state;
- (unsigned short)displayClass;
@end

@interface NSObject (SimulatorPrivate)
+ (id)sharedServiceContextForDeveloperDir:(NSString *)path error:(NSError **)error;
- (id)defaultDeviceSetWithError:(NSError **)error;
- (id)io;
- (void)updateIOPorts;
- (id)portIdentifier;
- (id)framebufferSurface;
- (void)registerScreenCallbacksWithUUID:(NSUUID *)uuid callbackQueue:(dispatch_queue_t)queue
                         frameCallback:(void (^)(void))frame
               surfacesChangedCallback:(void (^)(id,id))surface
             propertiesChangedCallback:(void (^)(id))properties;
- (void)unregisterScreenCallbacksWithUUID:(NSUUID *)uuid;
- (mach_port_t)lookup:(NSString *)service error:(NSError **)error;
- (instancetype)initWithDevice:(id)device error:(NSError **)error;
- (void)sendWithMessage:(void *)packet freeWhenDone:(BOOL)release
        completionQueue:(dispatch_queue_t)queue completion:(void (^)(NSError *))completion;
@end

#define CHECK(test, ...) do { if (!(test)) { NSLog(__VA_ARGS__); exit(1); } } while (0)
static double now(void) { return NSProcessInfo.processInfo.systemUptime; }
static void pump(double seconds) {
    double deadline = now() + seconds;
    while (now() < deadline) {
        [NSRunLoop.currentRunLoop runMode:NSDefaultRunLoopMode
                                beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.003]];
    }
}

static id findPhone(NSString *udid) {
    NSString *dev = NSProcessInfo.processInfo.environment[@"DEVELOPER_DIR"];
    CHECK(dlopen("/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator",
                 RTLD_NOW | RTLD_GLOBAL), @"CoreSimulator: %s", dlerror());
    BOOL loaded = NO;
    for (NSString *folder in @[@"../SharedFrameworks", @"Library/PrivateFrameworks"]) {
        NSString *path = [[dev stringByAppendingPathComponent:folder]
                          stringByAppendingPathComponent:@"SimulatorKit.framework/SimulatorKit"];
        if (dlopen(path.fileSystemRepresentation, RTLD_NOW | RTLD_GLOBAL)) {
            loaded = YES;
            break;
        }
    }
    CHECK(loaded, @"SimulatorKit: %s", dlerror());
    NSError *error = nil;
    id ctx = [NSClassFromString(@"SimServiceContext") sharedServiceContextForDeveloperDir:dev error:&error];
    id set = [ctx defaultDeviceSetWithError:&error];
    CHECK(set, @"No device set: %@", error);
    for (id phone in [set valueForKey:@"devices"])
        if ([[[phone valueForKey:@"UDID"] UUIDString] isEqualToString:udid]) return phone;
    return nil;
}

// Use one live client per drag. A successful enqueue is never the test oracle.
typedef void (^Contact)(int phase, double x, double y);
static Contact legacyInput(id phone) {
    typedef void *(*Mouse)(CGPoint *, CGPoint *, uint32_t, NSUInteger, CGSize, uint32_t);
    Mouse mouse = (Mouse)dlsym(RTLD_DEFAULT, "IndigoHIDMessageForMouseNSEvent");
    Class cls = NSClassFromString(@"_TtC12SimulatorKit24SimDeviceLegacyHIDClient");
    NSError *error = nil;
    id client = [[cls alloc] initWithDevice:phone error:&error];
    CHECK(mouse && client, @"Indigo client unavailable: %@", error);
    return ^(int phase, double x, double y) {
        CGPoint point = CGPointMake(x, y);
        // A continuing contact is another down at the updated position.
        void *message = mouse(&point, NULL, 0x32, phase == 2 ? 2 : 1, CGSizeMake(1, 1), 0);
        CHECK(message, @"No touch packet");
        [client sendWithMessage:message freeWhenDone:YES completionQueue:dispatch_get_main_queue()
                     completion:^(NSError *failure) { CHECK(!failure, @"Indigo failed: %@", failure); }];
    };
}

static NSString *const digitizer = @"com.apple.coredevice.feature.remote.hid.digitizer";

static xpc_object_t envelope(const char *type, bool barrier, xpc_object_t body) {
    xpc_object_t request = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_string(request, "featureIdentifier", digitizer.UTF8String);
    xpc_dictionary_set_string(request, "messageType", type);
    xpc_dictionary_set_bool(request, "isBarrier", barrier);
    xpc_dictionary_set_value(request, "payload", body);
    return request;
}

static Contact deviceInput(id phone) {
    typedef xpc_object_t (*Endpoint)(mach_port_t, uint64_t, uint64_t);
    typedef void (*Enable)(xpc_connection_t);
    Endpoint make = (Endpoint)dlsym(RTLD_DEFAULT, "xpc_endpoint_create_mach_port_4sim");
    Enable enable = (Enable)dlsym(RTLD_DEFAULT, "xpc_connection_enable_sim2host_4sim");
    CHECK(make && enable, @"No simulator XPC transport");
    NSError *error = nil;
    mach_port_t port = [phone lookup:digitizer error:&error];
    CHECK(port != MACH_PORT_NULL, @"No guest digitizer: %@", error);
    xpc_object_t endpoint = make(port, 0, 0);
    CHECK(endpoint, @"No simulator endpoint");
    xpc_connection_t conn = xpc_connection_create_from_endpoint(endpoint);
    CHECK(conn, @"No HID connection");
    enable(conn);
    dispatch_queue_t queue = dispatch_queue_create("dev.whit.stories.hid", DISPATCH_QUEUE_SERIAL);
    xpc_connection_set_target_queue(conn, queue);
    xpc_connection_set_event_handler(conn, ^(xpc_object_t event) {
        if (xpc_get_type(event) == XPC_TYPE_ERROR) NSLog(@"HID error: %@", event);
    });
    xpc_connection_resume(conn);
    // Wait for dtuhidd with a no-key barrier before beginning a real contact.
    xpc_object_t neutral = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_uint64(neutral, "usageCode", 0);
    xpc_dictionary_set_uint64(neutral, "state", 2);
    dispatch_semaphore_t ready = dispatch_semaphore_create(0);
    xpc_connection_send_message_with_reply(conn, envelope("IndigoKeyboardButtonEvent", true, neutral),
                                            queue, ^(xpc_object_t reply) {
        if (xpc_get_type(reply) == XPC_TYPE_DICTIONARY) dispatch_semaphore_signal(ready);
    });
    CHECK(!dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 4*NSEC_PER_SEC)),
          @"No dtuhidd reply");
    return ^(int phase, double x, double y) {
        xpc_object_t coords = xpc_dictionary_create(NULL, NULL, 0);
        xpc_dictionary_set_double(coords, "x", x);
        xpc_dictionary_set_double(coords, "y", y);
        xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
        xpc_dictionary_set_value(payload, "pointOne", coords);
        xpc_dictionary_set_uint64(payload, "eventType", phase);
        xpc_dictionary_set_uint64(payload, "target", 0);
        xpc_dictionary_set_uint64(payload, "edge", 0);
        xpc_connection_send_message(conn, envelope("IndigoDigitizerEvent", false, payload));
    };
}

static int callbacks;
static BOOL surfaceChanged;
static id panel;

#include "Live.h"

int main(int argc, char **argv) {
    @autoreleasepool {
        CHECK(argc == 3, @"Expected a simulator UDID and geometry file");
        NSLog(@"Host started");
        id phone = findPhone(@(argv[1]));
        CHECK(phone, @"Device not found");
        NSString *version = [NSBundle bundleForClass:NSClassFromString(@"SimDevice")].infoDictionary[@"CFBundleVersion"];
        CHECK(version.length, @"No CoreSimulator version");
        BOOL modern = [version compare:@"1155.4" options:NSNumericSearch] != NSOrderedAscending;
        NSLog(@"CoreSimulator %@, HID=%@",version,modern ? @"dtuhidd" : @"Indigo");
        id io = [phone io];
        [io updateIOPorts];
        for (id port in [io valueForKey:@"deviceIOPorts"]) {
            if (![[port portIdentifier] isEqual:@"com.apple.framebuffer.display"]) continue;
            if (![port respondsToSelector:@selector(descriptor)]) continue;
            id desc = [(id<Port>)port descriptor];
            if (![desc respondsToSelector:@selector(framebufferSurface)]) continue;
            if ([desc respondsToSelector:@selector(state)]) {
                id state = [(id<Display>)desc state];
                if ([state respondsToSelector:@selector(displayClass)] &&
                    [(id<Display>)state displayClass] != 0) continue;
            }
            panel = desc;
            break;
        }
        CHECK(panel, @"No built-in screen");
        NSLog(@"Found main display");
        NSUUID *token = [NSUUID UUID];
        [panel registerScreenCallbacksWithUUID:token callbackQueue:dispatch_get_main_queue()
              frameCallback:^{ callbacks++; } surfacesChangedCallback:^(id a, id b) { surfaceChanged = YES; callbacks++; }
              propertiesChangedCallback:^(id properties) {}];
        NSLog(@"Registered screen callbacks");
        Contact send = modern ? deviceInput(phone) : legacyInput(phone);
        const char *commands = getenv("WHIT_RESET_FIFO");
        CHECK(commands, @"Expected WHIT_RESET_FIFO");
        int result = liveStream(send, argv[2], commands);
        [panel unregisterScreenCallbacksWithUUID:token];
        return result;
    }
}
