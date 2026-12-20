// Included by the macOS probe. Pipes carry raw crops, never the full display.
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <unistd.h>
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

static BOOL livePixels(LiveCrop g, id object, uint8_t *rgba) {
    if (!object) return NO;
    IOSurfaceRef s = (__bridge IOSurfaceRef)object;
    if (IOSurfaceGetWidth(s) != g.screenW || IOSurfaceGetHeight(s) != g.screenH) return NO;
    CHECK(IOSurfaceGetPixelFormat(s) == 'BGRA', @"Expected BGRA, got %08x", IOSurfaceGetPixelFormat(s));
    static uint32_t lastID, lastSeed;
    uint32_t index = IOSurfaceGetID(s), seed = IOSurfaceGetSeed(s);
    if (index == lastID && seed == lastSeed) return NO;
    if (IOSurfaceLock(s, kIOSurfaceLockReadOnly, NULL)) return NO;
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

static int writePacket(NSData *packet) {
    // zlib framing is also HTTP deflate. The bridge can serve the exact same
    // bytes without touching RGBA or encoding the crop again for another tab.
    const uint8_t *src = packet.bytes;
    uLong length = packet.length - 8;
    uLongf encoded = compressBound(length);
    NSMutableData *buffer = [NSMutableData dataWithLength:12 + encoded];
    uint8_t *dst = buffer.mutableBytes;
    if (compress2(dst+12, &encoded, src+8, length, Z_BEST_SPEED) != Z_OK) return EIO;
    memcpy(dst, src, 8);
    uint32_t size = (uint32_t)encoded;
    memcpy(dst+8, &size, sizeof(size));
    const uint8_t *p = dst;
    size_t remaining = encoded + 12;
    while (remaining) {
        ssize_t n = write(STDOUT_FILENO, p, remaining);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return n < 0 ? errno : EIO;
        p += n;
        remaining -= n;
    }
    return 0;
}

static int liveStream(Contact send, const char *path) {
    LiveCrop g = liveGeometry(path);
    signal(SIGPIPE, SIG_IGN);
    CHECK(fcntl(STDIN_FILENO, F_SETFL, fcntl(STDIN_FILENO, F_GETFL) | O_NONBLOCK) == 0,
          @"Nonblocking input setup failed");
    dispatch_queue_t writer = dispatch_queue_create("dev.whit.probe.writer", DISPATCH_QUEUE_SERIAL);
    dispatch_group_t flight = dispatch_group_create();
    __block int writeError = 0;
    size_t bytes = 8 + (size_t)g.w * g.h * 4;
    NSMutableData *next = [NSMutableData dataWithLength:bytes], *last = nil;
    // The probe runs on little-endian Macs.
    uint32_t header[] = { (uint32_t)g.w, (uint32_t)g.h };
    memcpy(next.mutableBytes, header, sizeof(header));
    char line[128], chunk[1024];
    size_t used = 0;
    double x = 0, y = 0, due = 0, refreshAt = 0;
    id surface = nil;
    BOOL down = NO;
    int result = 0;
    for (;;) @autoreleasepool {
        pump(.001);
        ssize_t n = read(STDIN_FILENO, chunk, sizeof(chunk));
        if (n == 0) break;
        if (n < 0 && errno != EAGAIN && errno != EINTR) { result = 1; break; }
        for (ssize_t i = 0; i < n; i++) {
            if (chunk[i] != '\n') {
                if (used < sizeof(line)) line[used++] = chunk[i];
                continue;
            }
            int phase;
            double u, v;
            char extra;
            if (used < sizeof(line)) line[used] = 0;
            BOOL valid = used < sizeof(line) && sscanf(line, "%d%lf%lf %c", &phase, &u, &v, &extra) == 3;
            used = 0;
            if (!valid || !(u >= 0 && u <= 1 && v >= 0 && v <= 1) ||
                phase < 0 || phase > 2 || (!down && phase != 0)) continue;
            // A lost tab can leave a contact down. Start the next drag cleanly.
            if (down && phase == 0) { send(2, x, y); pump(.02); }
            // A pointer captured outside the pad still targets its last pixel.
            x = (g.left + MIN(u * g.w, g.w - 1)) / g.screenW;
            y = (g.top + MIN(v * g.h, g.h - 1)) / g.screenH;
            send(phase, x, y);
            down = phase != 2;
        }
        // Only the writer owns the in-flight packet. Don't queue stale frames.
        if (now() < due || dispatch_group_wait(flight, DISPATCH_TIME_NOW)) continue;
        if (writeError) break;
        due = now() + 1.0/60;
        // The display proxy is remote. Revalidate occasionally in case of remount.
        if (!surface || now() >= refreshAt) {
            surface = [panel framebufferSurface];
            refreshAt = now() + .25;
        }
        if (!livePixels(g, surface, (uint8_t *)next.mutableBytes + 8) || (last && [next isEqualToData:last])) continue;
        NSMutableData *reuse = last;
        last = next;
        next = reuse ?: [last mutableCopy];
        dispatch_group_async(flight, writer, ^{
            @autoreleasepool { writeError = writePacket(last); }
        });
    }
    if (down) { send(2, x, y); pump(.05); }
    // Give an active receiver the final packet. A stalled reader cannot keep
    // the probe process alive when its input closes.
    if (!dispatch_group_wait(flight, dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC)) && writeError) {
        NSLog(@"Frame pipe closed: %s", strerror(writeError));
        result = 1;
    }
    return result;
}
