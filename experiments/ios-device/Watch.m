// Observe a dedicated window, retaining only marker coordinates and host times.
#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <CoreVideo/CoreVideo.h>
#include <mach/mach_time.h>
#include <unistd.h>

static FILE *trace;
static double msPerTick, scale, originX, originY;
static BOOL ready, web;
static SCStream *stream;

typedef struct { int count; double x, y; } Dot;

static char detect(CVPixelBufferRef image, Dot *dot) {
    const uint8_t *pixels = CVPixelBufferGetBaseAddress(image);
    int w = (int)CVPixelBufferGetWidth(image), h = (int)CVPixelBufferGetHeight(image);
    size_t stride = CVPixelBufferGetBytesPerRow(image);
    // Before calibration the centered blue dot must intersect the window midline.
    // Afterwards stay inside the pad, away from the page's mint logo.
    int left = MAX(0, floor(ready ? originX : w * .5 - 24 * scale));
    int right = MIN(w, ceil(ready ? originX + 320 * scale : w * .5 + 24 * scale));
    int top = MAX(0, floor(ready ? originY : (web ? h * .5 : 0)));
    int bottom = MIN(h, ceil(ready ? originY + 192 * scale : h));
    Dot dots[3] = {0};
    for (int y = top; y < bottom; ++y) {
        const uint8_t *p = pixels + y * stride + left * 4;
        for (int x = left; x < right; ++x, p += 4) {
            int b = p[0], g = p[1], r = p[2], k;
            if (g < 120) continue;
            if (abs(r-101) <= 20 && abs(g-159) <= 20 && b >= 235) k = 0;
            else if (ready && abs(r-69) <= 20 && g >= 220 && abs(b-175) <= 20) k = 1;
            else if (ready && r >= 235 && abs(g-146) <= 20 && abs(b-92) <= 20) k = 2;
            else continue;
            dots[k].count++;
            dots[k].x += x + .5;
            dots[k].y += y + .5;
        }
    }
    for (int k = 0; k < 3; ++k) {
        double area = dots[k].count / (scale * scale);
        if (area < 150 || area > 310) continue; // radius 9 pt, antialiased
        *dot = dots[k];
        dot->x /= dot->count;
        dot->y /= dot->count;
        if (!ready) {
            originX = dot->x - 160 * scale;
            originY = dot->y - 96 * scale;
            NSLog(@"Calibrated %dx%d window, pad origin %.1f %.1f px, scale %.2f", w, h, originX, originY, scale);
        }
        dot->x = (dot->x - originX) / scale;
        dot->y = (dot->y - originY) / scale;
        return "BGR"[k];
    }
    return '?';
}

@interface Observer : NSObject <SCStreamOutput, SCStreamDelegate>
@end

@implementation Observer
- (void)stream:(SCStream *)sender didStopWithError:(NSError *)error {
    NSLog(@"Capture stopped: %@", error);
    exit(1);
}

- (void)stream:(SCStream *)sender didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    double received = mach_absolute_time() * msPerTick;
    if (type != SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sample)) return;
    NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
    NSDictionary *info = attachments.firstObject;
    NSNumber *status = info[SCStreamFrameInfoStatus];
    if (!status || (status.integerValue != SCFrameStatusComplete &&
                    (ready || status.integerValue != SCFrameStatusStarted))) return;
    // This attachment uses raw mach_absolute_time ticks, not CMTime or callback time.
    double display = [info[SCStreamFrameInfoDisplayTime] unsignedLongLongValue] * msPerTick;
    CVPixelBufferRef image = CMSampleBufferGetImageBuffer(sample);
    Dot dot = {0};
    char color = '?';
    if (image && CVPixelBufferGetPixelFormatType(image) == kCVPixelFormatType_32BGRA &&
        CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly) == kCVReturnSuccess) {
        color = detect(image, &dot);
        CVPixelBufferUnlockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
    }
    if (status.integerValue == SCFrameStatusComplete) {
        static int missing;
        if ((color == '?' || display <= 0) && ++missing <= 3)
            NSLog(@"Incomplete marker or timestamp: %c display=%.3f received=%.3f", color, display, received);
        fprintf(trace, "%.6f,%.6f,%c,%.3f,%.3f,%d\n", display, received, color, dot.x, dot.y, dot.count);
        fflush(trace);
    }
    if (!ready && color == 'B') {
        ready = YES;
        puts("ready");
        fflush(stdout);
    }
}
@end

static void observe(SCWindow *window) {
    SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
    SCStreamConfiguration *config = [SCStreamConfiguration new];
    scale = filter.pointPixelScale;
    config.width = lround(filter.contentRect.size.width * scale);
    config.height = lround(filter.contentRect.size.height * scale);
    config.ignoreShadowsSingleWindow = YES;
    config.includeChildWindows = NO;
    config.showsCursor = NO;
    config.pixelFormat = kCVPixelFormatType_32BGRA;
    config.colorSpaceName = kCGColorSpaceSRGB;
    config.minimumFrameInterval = kCMTimeZero;
    config.queueDepth = 3;
    static Observer *observer;
    observer = [Observer new];
    stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:observer];
    NSError *error = nil;
    if (![stream addStreamOutput:observer type:SCStreamOutputTypeScreen sampleHandlerQueue:dispatch_get_main_queue() error:&error]) {
        NSLog(@"Cannot attach observer: %@", error);
        exit(1);
    }
    [stream startCaptureWithCompletionHandler:^(NSError *failure) {
        if (failure) { NSLog(@"Cannot start capture: %@", failure); exit(1); }
    }];
}

static void findWindow(pid_t pid, NSString *title, int retries) {
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:YES
        completionHandler:^(SCShareableContent *content, NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (error) { NSLog(@"Cannot list windows: %@", error); exit(1); }
            for (SCWindow *window in content.windows) {
                if (window.owningApplication.processID != pid || ![window.title containsString:title]) continue;
                observe(window);
                return;
            }
            if (!retries) { NSLog(@"No on-screen %@ window for PID %d", title, pid); exit(1); }
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 200 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                findWindow(pid, title, retries - 1);
            });
        });
    }];
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc != 3 || (strcmp(argv[1], "web") && strcmp(argv[1], "metal"))) return 2;
        char *end;
        long pid = strtol(argv[2], &end, 10);
        if (*end || pid <= 0 || pid > INT_MAX) return 2;
        [NSApplication sharedApplication];
        if (!CGPreflightScreenCaptureAccess()) { NSLog(@"Skipping observer: no screen capture permission"); return 77; }
        mach_timebase_info_data_t clock;
        mach_timebase_info(&clock);
        msPerTick = (double)clock.numer / clock.denom / 1e6;
        trace = fopen("watch.csv", "w");
        if (!trace) { perror("watch.csv"); return 1; }
        fputs("display,received,color,x,y,count\n", trace);
        fflush(trace);
        web = !strcmp(argv[1], "web");
        findWindow((pid_t)pid, web ? @"Whit Stories" : @"Whit Metal", 30);
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 12 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            if (!ready) { NSLog(@"No initial blue marker before timeout"); exit(1); }
        });
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            while (getchar() != EOF) {}
            dispatch_async(dispatch_get_main_queue(), ^{
                if (!stream) exit(0);
                [stream stopCaptureWithCompletionHandler:^(NSError *error) {
                    if (error) NSLog(@"Cannot stop observer: %@", error);
                    exit(error ? 1 : 0);
                }];
            });
        });
    }
    [NSApp run];
}
