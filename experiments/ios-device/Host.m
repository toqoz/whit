// macOS-only feasibility probe. Private interfaces stay out of the guest app.
// Protocol references and test scope are documented alongside the probe.
#import <AppKit/AppKit.h>
#import <CoreImage/CoreImage.h>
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

@interface NSObject (SimulatorProbe)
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
    dispatch_queue_t queue = dispatch_queue_create("dev.whit.probe.hid", DISPATCH_QUEUE_SERIAL);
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

#ifndef PROBE_browser
// Inspect only the center strip of the portrait screen, away from system UI.
static CIContext *pixels;
static FILE *frames;
static char lastColor;
static double lastX, lastY;
static void sample(void) {
    @autoreleasepool {
        id object = [panel framebufferSurface];
        if (!object) return;
        IOSurfaceRef surface = (__bridge IOSurfaceRef)object;
        static uint32_t prevID, prevSeed;
        uint32_t index = IOSurfaceGetID(surface), seed = IOSurfaceGetSeed(surface);
        if (index == prevID && seed == prevSeed) return;
        if (!prevID) NSLog(@"Surface %zux%zu format=%08x", IOSurfaceGetWidth(surface),
                           IOSurfaceGetHeight(surface), IOSurfaceGetPixelFormat(surface));
        prevID = index;
        prevSeed = seed;
        CIImage *image = [CIImage imageWithIOSurface:surface];
        CHECK(image, @"Unsupported IOSurface format");
        enum { W = 200, H = 400, ROWS = 120 };
        uint8_t rgb[ROWS][W][4];
        if (IOSurfaceGetPixelFormat(surface) == 'BGRA') {
            if (IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL)) return;
            size_t width = IOSurfaceGetWidth(surface), height = IOSurfaceGetHeight(surface);
            size_t stride = IOSurfaceGetBytesPerRow(surface);
            const uint8_t *base = IOSurfaceGetBaseAddress(surface);
            for (int y = 0; y < ROWS; ++y) {
                size_t row = ((H-ROWS)/2 + y) * height / H;
                for (int x = 0; x < W; ++x) {
                    const uint8_t *p = base + row*stride + 4*(x*width/W);
                    rgb[y][x][0] = p[2];
                    rgb[y][x][1] = p[1];
                    rgb[y][x][2] = p[0];
                }
            }
            IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL);
        } else {
            CGAffineTransform scale = CGAffineTransformMakeScale(W / image.extent.size.width,
                                                                 H / image.extent.size.height);
            [pixels render:[image imageByApplyingTransform:scale] toBitmap:rgb rowBytes:W*4
                    bounds:CGRectMake(0,(H-ROWS)/2,W,ROWS) format:kCIFormatRGBA8 colorSpace:nil];
        }
        int count[3] = {}, sx[3] = {}, sy[3] = {};
        for (int y = 0; y < ROWS; ++y) for (int x = 0; x < W; ++x) {
            uint8_t *p = rgb[y][x];
            for (int c = 0; c < 3; ++c) {
                if (p[c] > 175 && p[(c+1)%3] < 90 && p[(c+2)%3] < 90) {
                    count[c]++; sx[c] += x; sy[c] += y;
                }
            }
        }
        for (int c = 0; c < 3; ++c) {
            if (count[c] < 80 || count[c] > 500) continue;
            double x = (sx[c]/(double)count[c]+0.5)/W;
            double y = ((H-ROWS)/2 + sy[c]/(double)count[c]+0.5)/H;
            char color = "RGB"[c];
            if (color == lastColor && fabs(x-lastX)<0.003 && fabs(y-lastY)<0.003) return;
            fprintf(frames,"%c,%.5f,%.5f\n",color,x,y);
            fflush(frames);
            lastColor = color;
            lastX = x;
            lastY = y;
            return;
        }
    }
}

static void observe(double duration) {
    double until = now() + duration;
    do {
        pump(0.008);
        sample();
    } while (now() < until);
}

static void expect(char color, double x, double y, int step) {
    double started = now();
    do {
        observe(0.015);
        if (lastColor == color && fabs(lastX-x)<.02 && fabs(lastY-y)<.02) {
            NSLog(@"Step %d: %c %.3f %.3f callbacks=%d",step,color,lastX,lastY,callbacks);
            CIImage *image = [CIImage imageWithIOSurface:(__bridge IOSurfaceRef)[panel framebufferSurface]];
            CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
            NSURL *file = [NSURL fileURLWithPath:[NSString stringWithFormat:@"%d-%c.png",step,color]];
            NSError *error = nil;
            BOOL saved = [pixels writePNGRepresentationOfImage:image toURL:file format:kCIFormatRGBA8
                                                    colorSpace:space options:@{} error:&error];
            CGColorSpaceRelease(space);
            CHECK(saved, @"PNG: %@",error);
            return;
        }
    } while (now() - started < 10);
    NSLog(@"Missing step %d, last=%c %.3f %.3f callbacks=%d", step, lastColor ?: '-',lastX,lastY,callbacks);
    exit(1);
}

#else
#include "Live.h"
#ifdef WHIT_PRESENTATION
#include "Metal.h"
#endif
#endif

int main(int argc, char **argv) {
    @autoreleasepool {
#ifdef PROBE_browser
        CHECK(argc == 3, @"Expected a simulator UDID and geometry file");
#else
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 65*NSEC_PER_SEC),
                       dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
            fprintf(stderr, "Simulator host timed out\n");
            _Exit(2);
        });
        CHECK(argc == 2, @"Expected a simulator UDID");
#endif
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
#ifdef PROBE_browser
        Contact send = modern ? deviceInput(phone) : legacyInput(phone);
        // Stories checks the actual pad pixels after HID setup. Preserve
        // the warm-up used by the standalone comparison probes.
        const char *commands = getenv("WHIT_RESET_FIFO");
        if (!commands) pump(2);
        int result;
#ifdef WHIT_PRESENTATION
        if (getenv("WHIT_METAL"))
            result = runMetal(send, liveGeometry(argv[2]));
        else
#endif
            result = liveStream(send, argv[2], commands);
        [panel unregisterScreenCallbacksWithUUID:token];
        return result;
#else
        frames = fopen("frames.csv","w");
        CHECK(frames, @"Cannot write frames.csv");
        pixels = [CIContext contextWithOptions:@{kCIContextCacheIntermediates:@NO}];
        expect('B', .5, .5, 0);
        Contact send = modern ? deviceInput(phone) : legacyInput(phone);
        pump(2);
        const CGPoint path[] = {{.2,.4},{.8,.4},{.3,.6},{.7,.6}};
        send(0, path[0].x, path[0].y);
        expect('G', .2, .4, 1);
        for (int segment = 1; segment < 4; ++segment) {
            CGPoint from = path[segment-1], to = path[segment];
            for (int i = 1; i <= 20; ++i) {
                double t = i/20.0;
                send(1, from.x + t*(to.x-from.x), from.y + t*(to.y-from.y));
                observe(0.040);
            }
            expect('G', to.x, to.y, segment+1);
        }
        send(2, .7, .6);
        expect('R', .7, .6, 5);
        [panel unregisterScreenCallbacksWithUUID:token];
        fclose(frames);
        return 0;
#endif
    }
}
