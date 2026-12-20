// macOS only. The source is the Simulator's live, composited BGRA display.
// No image encoder, network, Core Image, CPU conversion or staging texture.
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>

@interface MetalPad : NSView
@property(nonatomic, copy) Contact contact;
@property(nonatomic) BOOL held;
@property(nonatomic) CGPoint point;
@end

@implementation MetalPad
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)forward:(NSEvent *)event phase:(int)phase {
    if (!_held && phase != 0) return;
    if (event) {
        CGPoint p = [self convertPoint:event.locationInWindow fromView:nil];
        _point = CGPointMake(fmax(0, fmin(1, p.x / self.bounds.size.width)),
                             fmax(0, fmin(1, p.y / self.bounds.size.height)));
    }
    _held = phase != 2;
    _contact(phase, _point.x, _point.y);
}
- (void)mouseDown:(NSEvent *)event { [self forward:event phase:0]; }
- (void)mouseDragged:(NSEvent *)event { [self forward:event phase:1]; }
- (void)mouseUp:(NSEvent *)event { [self forward:event phase:2]; }
@end

// Updated on the main queue only. GPU completion and presentation callbacks
// can arrive in either order, including after a new input has been sent.
@interface MetalFrame : NSObject {
@public
    int serial, phase;
    double x, y, hid, sampled, acquired, submitted, gpu, presented;
    BOOL verified, showed;
}
@end
@implementation MetalFrame
@end

static BOOL metalBusy;
static int metalSerial, metalMatched = -1, metalPresented;
static double metalHID;
static FILE *metalTrace;

// Only used during the scripted test. Each move travels much further than
// the diameter of the dot. The lift stays in place and changes color.
static void metalFinish(MetalFrame *f) {
    if (!f->verified || !f->showed || f->serial != metalSerial || f->serial == metalMatched) return;
    // Some virtual GPUs consistently return zero, even for the initial
    // frame. Keep that missing value. Use only independent window pixels
    // to prove presentation in that case.
    if (f->presented > 0 && f->serial) metalPresented++;
    metalMatched = f->serial;
    fprintf(metalTrace, "%d,%d,%.8f,%.8f,%.6f,%.6f,%.6f,%.6f,%.6f,%.6f\n",
            f->serial, f->phase, f->x, f->y, f->hid, f->sampled, f->acquired, f->submitted,
            f->gpu, f->presented);
    fflush(metalTrace);
}

static BOOL metalMarker(uint8_t *b, MetalFrame *f) {
    int rgb = !f->serial ? 0x659fff : f->phase == 2 ? 0xff925c : 0x45f0af;
    for (int i = 0; i < 3; ++i, rgb >>= 8)
        if (abs((int)b[i] - (rgb & 255)) > 24) return NO;
    return YES;
}

static void metalDraw(CAMetalLayer *layer, id<MTLCommandQueue> queue, id surface,
                      LiveCrop g, MetalFrame *f, uint32_t seed) {
    IOSurfaceRef src = (__bridge IOSurfaceRef)surface;
    id<CAMetalDrawable> drawable = layer.nextDrawable;
    double acquired = liveMs();
    if (!drawable || IOSurfaceGetSeed(src) != seed) {
        IOSurfaceDecrementUseCount(src);
        dispatch_async(dispatch_get_main_queue(), ^{ metalBusy = NO; surfaceChanged = YES; });
        return;
    }
    id<MTLDevice> device = queue.device;
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                   width:g.screenW height:g.screenH mipmapped:NO];
    desc.storageMode = MTLStorageModeShared;
    desc.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> texture = [device newTextureWithDescriptor:desc iosurface:src plane:0];
    CHECK(texture, @"Could not import Simulator IOSurface");
    CHECK(drawable.texture.width == g.w && drawable.texture.height == g.h,
          @"Wrong drawable size: %lux%lu", (unsigned long)drawable.texture.width,
          (unsigned long)drawable.texture.height);
    id<MTLCommandBuffer> buffer = [queue commandBuffer];
    id<MTLBlitCommandEncoder> blit = [buffer blitCommandEncoder];
    CHECK(blit, @"Cannot create Metal blit encoder");
    [blit copyFromTexture:texture sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(g.left,g.top,0)
               sourceSize:MTLSizeMake(g.w,g.h,1) toTexture:drawable.texture destinationSlice:0
         destinationLevel:0 destinationOrigin:MTLOriginMake(0,0,0)];
    id<MTLBuffer> marker = nil;
    if (f) {
        // Check the actual destination, not the input serial or source pixels.
        marker = [device newBufferWithLength:256 options:MTLResourceStorageModeShared];
        CHECK(marker, @"Cannot allocate marker readback");
        [blit copyFromTexture:drawable.texture sourceSlice:0 sourceLevel:0
                 sourceOrigin:MTLOriginMake(f->x*g.w, f->y*g.h, 0)
                   sourceSize:MTLSizeMake(1,1,1) toBuffer:marker destinationOffset:0
       destinationBytesPerRow:256 destinationBytesPerImage:256];
        [drawable addPresentedHandler:^(id<MTLDrawable> d) {
            double when = 1000 * d.presentedTime;
            dispatch_async(dispatch_get_main_queue(), ^{
                f->presented = when;
                f->showed = YES;
                metalFinish(f);
            });
        }];
    }
    [blit endEncoding];
    [buffer addCompletedHandler:^(id<MTLCommandBuffer> done) {
        CHECK(done.status == MTLCommandBufferStatusCompleted, @"GPU failure: %@", done.error);
        IOSurfaceRef held = (__bridge IOSurfaceRef)surface;
        BOOL stable = IOSurfaceGetSeed(held) == seed;
        IOSurfaceDecrementUseCount(held);
        BOOL match = f && stable && metalMarker(marker.contents, f);
        double end = done.GPUEndTime * 1000;
        dispatch_async(dispatch_get_main_queue(), ^{
            metalBusy = NO;
            if (!stable) surfaceChanged = YES;
            if (match) {
                f->gpu = end;
                f->verified = YES;
                metalFinish(f);
            }
        });
    }];
    [buffer presentDrawable:drawable];
    double submit = liveMs();
    if (f) { f->acquired = acquired; f->submitted = submit; }
    [buffer commit];
}

// Observe only this process's test window, and only when explicitly enabled.
static NSTask *metalWatch(NSPipe *control) {
    NSString *path = [NSProcessInfo.processInfo.arguments[0].stringByDeletingLastPathComponent
                        stringByAppendingPathComponent:@"watch"];
    if (![NSFileManager.defaultManager isExecutableFileAtPath:path]) return nil;
    NSTask *task = [NSTask new];
    task.executableURL = [NSURL fileURLWithPath:path];
    task.arguments = @[@"metal", @(getpid()).stringValue];
    task.standardInput = control;
    NSPipe *output = [NSPipe pipe];
    task.standardOutput = output;
    NSError *error = nil;
    CHECK([task launchAndReturnError:&error], @"Watch: %@", error);
    __block BOOL ready = NO;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        NSData *data = output.fileHandleForReading.availableData;
        dispatch_async(dispatch_get_main_queue(), ^{ ready = data.length > 0; });
    });
    double until = liveMs() + 12000;
    while (!ready && task.running && liveMs() < until) pump(.01);
    NSLog(@"Window observer ready=%d", ready);
    return task;
}

static int runMetal(Contact send, LiveCrop g) {
    BOOL test = !strcmp(getenv("TEST_BROWSER") ?: "0", "1");
    if (test) {
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 90*NSEC_PER_SEC),
                       dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
            fprintf(stderr, "Metal playback timed out\n");
            _Exit(2);
        });
    }
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
    [NSApp finishLaunching];
    id<MTLDevice> device = MTLCreateSystemDefaultDevice();
    id<MTLCommandQueue> queue = [device newCommandQueue];
    CHECK(queue, @"Metal unavailable");
    CAMetalLayer *layer = [CAMetalLayer layer];
    layer.device = device;
    layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
    layer.framebufferOnly = NO;
    layer.opaque = YES;
    NSRect rect = NSMakeRect(0, 0, 320, 192);
    NSWindow *win = [[NSWindow alloc] initWithContentRect:rect
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
              backing:NSBackingStoreBuffered defer:NO];
    win.releasedWhenClosed = NO;
    win.ignoresMouseEvents = test;
    win.title = @"Whit Metal";
    MetalPad *pad = [[MetalPad alloc] initWithFrame:rect];
    pad.layer = layer;
    pad.wantsLayer = YES;
    win.contentView = pad;
    [win center];
    [win makeKeyAndOrderFront:nil];
    [NSApp activate];
    layer.drawableSize = CGSizeMake(g.w, g.h);
    [CATransaction flush];
    NSLog(@"Metal: %@, crop %dx%d, sync=%d", device.name, g.w, g.h, layer.displaySyncEnabled);
    __block int phase = -1;
    __block double x = .5, y = .5;
    pad.contact = ^(int p, double u, double v) {
        phase = p; x = u; y = v;
        metalSerial++;
        metalHID = liveMs();
        send(p, (g.left + MIN(u * g.w, g.w - 1)) / g.screenW,
                (g.top + MIN(v * g.h, g.h - 1)) / g.screenH);
    };
    FILE *script = NULL;
    BOOL finished = NO;
    if (test) {
        script = fopen(getenv("WHIT_GESTURE"), "r");
        metalTrace = fopen("metal.csv", "w");
        char header[100];
        CHECK(script && metalTrace && fgets(header, sizeof(header), script), @"Missing gesture or trace");
        fprintf(metalTrace, "id,phase,x,y,hid,sampled,acquired,submitted,gpu,presented\n");
    }
    NSPipe *control = [NSPipe pipe];
    NSTask *watch = nil;
    dispatch_queue_t render = dispatch_queue_create("dev.whit.blit", DISPATCH_QUEUE_SERIAL);
    uint32_t lastID = 0, lastSeed = 0;
    int seen = -1, observed = -1;
    double verify = 0, active = 0, advance = 0, deadline = liveMs() + 15000;
    while (win.visible) @autoreleasepool {
        NSEvent *event = [NSApp nextEventMatchingMask:NSEventMaskAny
            untilDate:[NSDate dateWithTimeIntervalSinceNow:liveMs() < active ? .002 :
                       (advance ? MIN(.04, MAX(0, (advance-liveMs())/1000)) : .04)]
            inMode:NSDefaultRunLoopMode dequeue:YES];
        if (event) [NSApp sendEvent:event];
        [NSApp updateWindows];
        double t = liveMs();
        if (test) {
            CHECK(t < deadline, @"Timed out waiting for drawable %d (last %d, callbacks %d)",
                  metalSerial, metalMatched, callbacks);
            if (metalMatched == metalSerial) {
                if (!advance) {
                    if (!metalSerial) watch = metalWatch(control);
                    // Same nominal spacing as the regular Web driver. Hold
                    // slow updates longer so the observer can see the image.
                    double target = metalHID + (metalSerial == 1 ? 850 : 200);
                    advance = MAX(liveMs() + 80, target);
                    deadline = advance + 10000;
                }
                if (t >= advance) {
                    int p, px, py;
                    if (fscanf(script, "%d,%d,%d", &p, &px, &py) != 3) {
                        CHECK(feof(script), @"Invalid gesture");
                        finished = YES;
                        pump(.35);
                        break;
                    }
                    NSEventType types[] = {NSEventTypeLeftMouseDown, NSEventTypeLeftMouseDragged, NSEventTypeLeftMouseUp};
                    CHECK(p >= 0 && p <= 2 && px >= 0 && px < 320 && py >= 0 && py < 192, @"Invalid event");
                    NSEvent *e = [NSEvent mouseEventWithType:types[p] location:NSMakePoint(px,192-py)
                        modifierFlags:0 timestamp:now() windowNumber:win.windowNumber context:nil
                        eventNumber:metalSerial+1 clickCount:1 pressure:p == 2 ? 0 : 1];
                    [pad forward:e phase:p];
                    advance = 0;
                    deadline = t + 10000;
                }
            }
        }
        if (seen != metalSerial) {
            seen = metalSerial;
            active = t + 160;
            verify = t + 32;
        }
        if (observed != callbacks) { observed = callbacks; active = MAX(active, t+12); }
        if (metalBusy) continue;
        id surface = [panel framebufferSurface];
        IOSurfaceRef s = (__bridge IOSurfaceRef)surface;
        if (!s || IOSurfaceGetWidth(s) != g.screenW || IOSurfaceGetHeight(s) != g.screenH) continue;
        CHECK(IOSurfaceGetPixelFormat(s) == 'BGRA', @"Expected BGRA");
        uint32_t index = IOSurfaceGetID(s), seed = IOSurfaceGetSeed(s);
        if (!surfaceChanged && index == lastID && seed == lastSeed && t < verify) continue;
        if (t >= verify) verify = (test && metalSerial != metalMatched) || t < metalHID + 100 ? t + 100 : INFINITY;
        surfaceChanged = NO;
        lastID = index; lastSeed = seed;
        MetalFrame *frame = nil;
        if (test && metalMatched != metalSerial) {
            frame = [MetalFrame new];
            frame->serial = metalSerial;
            frame->phase = phase;
            frame->x = x; frame->y = y;
            frame->hid = metalHID;
            frame->sampled = liveMs();
        }
        metalBusy = YES;
        IOSurfaceIncrementUseCount(s);
        dispatch_async(render, ^{
            @autoreleasepool { metalDraw(layer, queue, surface, g, frame, seed); }
        });
    }
    if (pad.held) [pad forward:nil phase:2];
    if (watch) {
        [control.fileHandleForWriting closeFile];
        double until = liveMs() + 5000;
        while (watch.running && liveMs() < until) pump(.02);
        if (watch.running) [watch terminate];
    }
    if (test) {
        fclose(script); fclose(metalTrace);
        CHECK(finished && metalMatched > 0 && metalMatched == metalSerial, @"Unmatched gesture");
        NSLog(@"Verified %d GPU markers, %d positive presentation times", metalMatched, metalPresented);
    }
    return 0;
}
