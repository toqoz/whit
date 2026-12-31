// Included by the macOS probe. Pipes carry only compressed crops, never the full display.
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <signal.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>
#include <mach/mach_time.h>
#include <zlib.h>

typedef struct { int screenW, screenH, left, top, w, h; } LiveCrop;

static LiveCrop liveGeometry(const char *path) {
    LiveCrop g = {0};
    double deadline = now() + 10;
    for (;;) {
        FILE *f = fopen(path, "r");
        if (f) {
            int n = fscanf(f, "%d%d%d%d%d%d", &g.screenW, &g.screenH, &g.left, &g.top, &g.w, &g.h);
            fclose(f);
            if (n == 6) break;
        }
        CHECK(now() < deadline, @"No geometry at %s", path);
        pump(.02);
    }
    CHECK(g.screenW > 0 && g.screenH > 0 && g.screenW <= 4096 && g.screenH <= 4096 &&
          g.w > 0 && g.h > 0 && g.left >= 0 && g.top >= 0 &&
          g.left <= g.screenW - g.w && g.top <= g.screenH - g.h, @"Invalid crop");
    return g;
}

// Same host clock as the Rust bridge. The input serial is a watermark;
// the browser verifies which point was actually presented from the pixels.
typedef struct {
    uint32_t width, height, length, serial;
    double sent, sampled, encoded;
} LiveHeader;
_Static_assert(sizeof(LiveHeader) == 40, "Unexpected host header layout");

static double liveMs(void) {
    static mach_timebase_info_data_t scale;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ mach_timebase_info(&scale); });
    return (double)mach_absolute_time() * scale.numer / scale.denom / 1e6;
}

static BOOL livePixels(LiveCrop g, id object, uint8_t *rgba, LiveHeader *header, BOOL force) {
    if (!object) return NO;
    IOSurfaceRef s = (__bridge IOSurfaceRef)object;
    if (IOSurfaceGetWidth(s) != g.screenW || IOSurfaceGetHeight(s) != g.screenH) return NO;
    CHECK(IOSurfaceGetPixelFormat(s) == 'BGRA', @"Expected BGRA, got %08x", IOSurfaceGetPixelFormat(s));
    static uint32_t lastID, lastSeed;
    uint32_t index = IOSurfaceGetID(s), seed = IOSurfaceGetSeed(s);
    if (!force && index == lastID && seed == lastSeed) return NO;
    if (IOSurfaceLock(s, kIOSurfaceLockReadOnly, NULL)) return NO;
    header->sampled = liveMs();
    const uint8_t *base = IOSurfaceGetBaseAddress(s);
    size_t stride = IOSurfaceGetBytesPerRow(s);
    for (int y = 0; y < g.h; y++) {
        const uint8_t *p = base + (g.top + y) * stride + 4 * g.left;
        for (int x = 0; x < g.w; x++, p += 4, rgba += 4) {
            rgba[0] = p[2]; rgba[1] = p[1]; rgba[2] = p[0]; rgba[3] = p[3];
        }
    }
    IOSurfaceUnlock(s, kIOSurfaceLockReadOnly, NULL);
    lastID = index;
    lastSeed = seed;
    return YES;
}

// Independent lossless frames permit skipping stale updates. Try runs of
// identical RGBA pixels, falling back to zlib for high-detail components.
static size_t pixelRuns(const uint32_t *pixels, size_t count, uint32_t *out, size_t capacity) {
    size_t words = 1;
    if (capacity < 3 * sizeof(*out)) return 0;
    out[0] = 0x31454c52; // "RLE1" on little-endian hosts, distinct from zlib.
    for (size_t i = 0; i < count;) {
        if (words + 2 > capacity / sizeof(*out)) return 0;
        size_t begin = i;
        uint32_t pixel = pixels[i++];
        while (i < count && pixels[i] == pixel) i++;
        out[words++] = (uint32_t)(i - begin);
        out[words++] = pixel;
    }
    return words * sizeof(*out);
}

static int writePacket(NSData *packet, LiveHeader header, NSMutableData *buffer) {
    // The browser inflates zlib itself, so the bridge never touches RGBA.
    const uint8_t *src = packet.bytes;
    uLong length = packet.length;
    uLongf encoded = compressBound(length);
    uint8_t *dst = buffer.mutableBytes;
    uint8_t *payload = dst + sizeof(header);
    size_t packed = pixelRuns((const uint32_t *)src, length / 4,
                              (uint32_t *)payload, MIN(encoded, 128 * 1024));
    if (packed) encoded = packed;
    else if (compress2(payload, &encoded, src, length, Z_BEST_SPEED) != Z_OK) return EIO;
    header.length = (uint32_t)encoded;
    header.encoded = liveMs();
    memcpy(dst, &header, sizeof(header));
    const uint8_t *p = dst;
    size_t remaining = encoded + sizeof(header);
    while (remaining) {
        ssize_t n = write(STDOUT_FILENO, p, remaining);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return n < 0 ? errno : EIO;
        p += n;
        remaining -= n;
    }
    return 0;
}

typedef struct {
    char line[128];
    size_t used;
    BOOL down, moving;
    double x, y;
    double pressed;     // when the current contact went down
    const char *shown;  // where the app names the last press it has shown
    LiveHeader header;
} LiveInput;

// UIKit can get a press and its release in one frame, from a quick click or
// after either side was busy, and a switch then ignores both. Hold the release
// until the app has shown the press. An app that does not answer still gets
// it, and no frame is sent meanwhile, so do not wait long.
static void awaitPress(const LiveInput *in) {
    double deadline = liveMs() + 2000;
    while (liveMs() < deadline) {
        FILE *f = fopen(in->shown, "r");
        double press = 0;
        if (f) {
            if (fscanf(f, "%lf", &press) != 1) press = 0;
            fclose(f);
        }
        // Both clocks are mach_absolute_time.
        if (press >= in->pressed) return;
        pump(.002);
    }
    fprintf(stderr, "Stories release without a shown press id=%u\n", in->header.serial);
}

static int readContact(LiveInput *in, LiveCrop g, Contact send) {
    char chunk[1024];
    ssize_t n = read(STDIN_FILENO, chunk, sizeof(chunk));
    if (n == 0) return 1;
    if (n < 0) return errno == EAGAIN || errno == EINTR ? 0 : -1;
    for (ssize_t i = 0; i < n; i++) {
        if (chunk[i] != '\n') {
            if (in->used < sizeof(in->line)) in->line[in->used++] = chunk[i];
            continue;
        }
        size_t len = in->used;
        in->used = 0;
        if (len == sizeof(in->line)) continue;
        in->line[len] = 0;
        int phase, offset = 0;
        double u, v;
        if (sscanf(in->line, "%d %lf %lf %n", &phase, &u, &v, &offset) != 3 ||
            !(u >= 0 && u <= 1 && v >= 0 && v <= 1) || phase < 0 || phase > 2 ||
            (!in->down && phase != 0)) continue;
        unsigned serial = 0;
        char extra;
        if (in->line[offset] && sscanf(in->line + offset, "%u %c", &serial, &extra) != 1) continue;
        if (in->down && phase == 0) { send(2, in->x, in->y); pump(.02); }
        if (phase == 2) awaitPress(in);
        // Captured pointers outside the pad still target its edge pixels.
        in->x = (g.left + MIN(u * g.w, g.w - 1)) / g.screenW;
        in->y = (g.top + MIN(v * g.h, g.h - 1)) / g.screenH;
        in->header.serial = serial;
        in->header.sent = liveMs();
        if (phase == 0) in->pressed = in->header.sent;
        in->down = phase != 2;
        in->moving = phase == 1;
#ifdef WHIT_TEST_REDRAW
        // Omit the first move in the second drag, before it reaches UIKit.
        if (in->moving && serial == 8) {
            fprintf(stderr, "Stories omitted move id=8\n");
            continue;
        }
#endif
        send(phase, in->x, in->y);
    }
    return 0;
}

// Only consult the fixture's last flushed contact on a stall. A stationary
// finger or a delayed draw alone is never a reason to repeat a move.
static BOOL behindMove(const char *path, LiveCrop g, const LiveInput *in) {
    if (!in->down || !in->moving) return NO;
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW);
    if (fd < 0) return NO;
    char tail[160];
    struct stat st;
    ssize_t n = -1;
    if (!fstat(fd, &st) && S_ISREG(st.st_mode)) {
        off_t start = MAX((off_t)0, st.st_size - (off_t)sizeof(tail));
        n = pread(fd, tail, sizeof(tail), start);
    }
    close(fd);
    if (n <= 0 || tail[n-1] != '\n') return NO;
    tail[n-1] = 0;
    const char *line = strrchr(tail, '\n');
    char phase;
    double timestamp, x, y;
    if (sscanf(line ? line+1 : tail, "%c,%lf,%lf,%lf", &phase, &timestamp, &x, &y) != 4 ||
        (phase != 'B' && phase != 'M')) return NO;
    // The trace uses pad coordinates. HID uses full-screen coordinates.
    // Allow one physical pixel for the Simulator's coordinate rounding.
    return fabs(x * g.w + g.left - in->x * g.screenW) > 1 ||
           fabs(y * g.h + g.top - in->y * g.screenH) > 1;
}

// Ask the mounted Stories pad to redisplay its own current state.
static BOOL requestRedraw(const char *path) {
    int fd = open(path, O_WRONLY | O_NONBLOCK | O_NOFOLLOW);
    if (fd < 0) return NO;
    struct stat st;
    BOOL sent = !fstat(fd, &st) && S_ISFIFO(st.st_mode) && write(fd, "!", 1) == 1;
    close(fd);
    return sent;
}

static BOOL padPixel(const uint8_t *p, int rgb) {
    return abs(p[0] - (rgb >> 16)) < 6 &&
           abs(p[1] - ((rgb >> 8) & 255)) < 6 &&
           abs(p[2] - (rgb & 255)) < 6;
}

// Layout can publish geometry while the simulator still shows the home
// screen or launch animation. Require the initial marker and the pad's
// own background all the way to the four corners of this same crop.
static BOOL initialPad(LiveCrop g, const uint8_t *rgba) {
    int bottom = (g.h - 1) * g.w;
    return padPixel(rgba + 4 * ((g.h / 2) * g.w + g.w / 2), 0x659FFF) &&
           padPixel(rgba, 0x101725) && padPixel(rgba + 4 * (g.w - 1), 0x101725) &&
           padPixel(rgba + 4 * bottom, 0x101725) &&
           padPixel(rgba + 4 * (bottom + g.w - 1), 0x101725);
}

static int liveStream(Contact send, const char *path, const char *commands) {
    LiveCrop g = liveGeometry(path);
    signal(SIGPIPE, SIG_IGN);
    CHECK(fcntl(STDIN_FILENO, F_SETFL, fcntl(STDIN_FILENO, F_GETFL) | O_NONBLOCK) == 0,
          @"Nonblocking input setup failed");
    NSString *docs = @(path).stringByDeletingLastPathComponent;
    NSString *shown = [docs stringByAppendingPathComponent:@"pressed.txt"];
    __block LiveInput in = { .shown = shown.fileSystemRepresentation,
                             .header = { .width = g.w, .height = g.h } };
    __block int status = 0;
    // Input and frame callbacks both run on main. They wake the run loop
    // directly, without waiting for the next polling interval.
    dispatch_source_t reader = dispatch_source_create(DISPATCH_SOURCE_TYPE_READ, STDIN_FILENO, 0,
                                                      dispatch_get_main_queue());
    dispatch_source_set_event_handler(reader, ^{
        if (!status) status = readContact(&in, g, send);
    });
    dispatch_resume(reader);
    dispatch_queue_t writer = dispatch_queue_create("dev.whit.stories.writer", DISPATCH_QUEUE_SERIAL);
    dispatch_group_t flight = dispatch_group_create();
    __block int writeError = 0;
    size_t bytes = (size_t)g.w * g.h * 4;
    NSMutableData *next = [NSMutableData dataWithLength:bytes], *last = nil;
    NSMutableData *encoded = [NSMutableData dataWithLength:sizeof(LiveHeader) + compressBound(bytes)];
    double due = 0, refreshAt = 0, seenInput = 0, activeUntil = 0;
    // A changed seed is a fast hint, not proof that pixels are unchanged.
    // Re-open and lock independently if an input hasn't produced new pixels.
    // Also retry startup readback if a display notification is missed.
    double verifyAt = 0, recoverAt = INFINITY;
    double padDeadline = liveMs() + 10000;
    NSString *contacts = [docs stringByAppendingPathComponent:@"touches.csv"];
    int observed = -1;
    id surface = nil;
    for (;;) @autoreleasepool {
        CFRunLoopRunInMode(kCFRunLoopDefaultMode, MAX(0.0, due - liveMs()) / 1000.0, true);
        if (status) break;
        double t = liveMs();
        if (seenInput != in.header.sent || observed != callbacks) {
            // A callback can slightly precede the updated seed. A short
            // fallback window also covers frames that never notify.
            activeUntil = MAX(activeUntil, t + (seenInput != in.header.sent ? 160 : 12));
            if (seenInput != in.header.sent) {
                verifyAt = MIN(verifyAt, t + 32);
                recoverAt = t + 250;
            }
            seenInput = in.header.sent;
            observed = callbacks;
        } else if (t < due) continue;
        if (dispatch_group_wait(flight, DISPATCH_TIME_NOW)) {
            due = t + 2;
            continue;
        }
        if (writeError) break;
        due = t + (t < activeUntil ? 2 : 100);
        BOOL verify = t >= verifyAt || t >= refreshAt;
        if (verify && t >= verifyAt) verifyAt = t + 100;
        if (!surface || verify || surfaceChanged) {
            surface = [panel framebufferSurface];
            surfaceChanged = NO;
            refreshAt = t + 2000;
        }
        BOOL changed = livePixels(g, surface, next.mutableBytes, &in.header, verify);
        if (!last) {
            CHECK(t < padDeadline, @"Timed out waiting for the initial Stories pad");
            if (!changed || !initialPad(g, next.bytes)) continue;
        }
        if (!changed || (last && [next isEqualToData:last])) {
            if (t >= recoverAt) {
                // Recover at most once for the latest input. New input and
                // release are processed on this same serial queue.
                recoverAt = INFINITY;
                if (behindMove(contacts.fileSystemRepresentation, g, &in)) {
                    fprintf(stderr, "Stories retry move id=%u hid=%.3f at=%.3f\n",
                            in.header.serial, in.header.sent, t);
                    send(1, in.x, in.y);
                } else {
                    fprintf(stderr, "Stories redraw id=%u hid=%.3f at=%.3f sent=%d\n",
                            in.header.serial, in.header.sent, t, requestRedraw(commands));
                }
            }
            continue;
        }
        verifyAt = recoverAt = INFINITY;
        NSMutableData *reuse = last;
        last = next;
        next = reuse ?: [NSMutableData dataWithLength:bytes];
        LiveHeader stamp = in.header;
        dispatch_group_async(flight, writer, ^{
            @autoreleasepool { writeError = writePacket(last, stamp, encoded); }
        });
    }
    dispatch_source_cancel(reader);
    if (in.down) { send(2, in.x, in.y); pump(.05); }
    if (!dispatch_group_wait(flight, dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC)) && writeError) {
        NSLog(@"Frame pipe closed: %s", strerror(writeError));
        return 1;
    }
    return status < 0;
}
