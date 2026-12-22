#import <UIKit/UIKit.h>
#import <QuartzCore/QuartzCore.h>
#include <mach/mach_time.h>
#include <fcntl.h>
#include <stdatomic.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>

static UIColor *padColor(unsigned rgb) {
    return [UIColor colorWithRed:((rgb >> 16) & 255) / 255.0
                           green:((rgb >> 8) & 255) / 255.0
                            blue:(rgb & 255) / 255.0 alpha:1];
}

#ifdef WHIT_SESSION
// A fresh view must not retain an earlier story or inherit its touches.
static unsigned mounts, releases;
static void sessionState(void) {
    NSString *state = [NSString stringWithFormat:@"%d %u %u", getpid(), mounts, releases];
    NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/session.txt"];
    if (![state writeToFile:path atomically:YES encoding:NSUTF8StringEncoding error:NULL]) abort();
}
#endif

@interface LivePad : UIView
#ifdef WHIT_SESSION
@property(nonatomic) BOOL tracking;
#endif
- (void)startPublishingAt:(NSString *)path scale:(CGFloat)scale;
@end

@implementation LivePad {
    CGPoint _point;
    UIColor *_color;
    FILE *_trace, *_guest, *_drawLog;
    BOOL _push;
    int _notifyFD;
    double _msPerTick;
    CGContextRef _bitmap;
    _Atomic(uint64_t) *_generation;
    size_t _mappedSize;
}

- (instancetype)initWithFrame:(CGRect)frame {
    if ((self = [super initWithFrame:frame])) {
        _notifyFD = -1;
        _point = CGPointMake(CGRectGetMidX(self.bounds), CGRectGetMidY(self.bounds));
        _color = padColor(0x659FFF);
        self.backgroundColor = padColor(0x101725);
        NSString *file = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/touches.csv"];
        _trace = fopen(file.fileSystemRepresentation, "w");
        NSString *log = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/guest.csv"];
#ifdef WHIT_STORIES_SMOKE
        // Keep the events leading up to a reset or a disconnect release.
        _guest = fopen(log.fileSystemRepresentation, "a");
#else
        _guest = fopen(log.fileSystemRepresentation, "w");
#endif
        if (!_trace || !_guest) abort();
        mach_timebase_info_data_t clock;
        mach_timebase_info(&clock);
        _msPerTick = (double)clock.numer / clock.denom / 1e6;
    }
    return self;
}

- (void)dealloc {
#ifdef WHIT_SESSION
    releases++;
    sessionState();
#endif
    if (_trace) fclose(_trace);
    if (_guest) fclose(_guest);
    if (_drawLog) fclose(_drawLog);
    if (_notifyFD >= 0) close(_notifyFD);
    if (_bitmap) CGContextRelease(_bitmap);
    if (_generation) munmap(_generation, _mappedSize);
}

// Capture this real UIKit layer before the system compositor presents it.
// Only the optional direct-view experiment creates a second render target.
- (void)publishView:(char)phase received:(double)received {
    if (!_bitmap) return;
    [self.layer displayIfNeeded];
    double displayed = mach_absolute_time() * _msPerTick;
    atomic_fetch_add_explicit(_generation, 1, memory_order_acq_rel);
    CGContextSaveGState(_bitmap);
    [self.layer renderInContext:_bitmap];
    CGContextRestoreGState(_bitmap);
    CGContextFlush(_bitmap);
    atomic_fetch_add_explicit(_generation, 1, memory_order_release);
    if (!phase) return;
    double published = mach_absolute_time() * _msPerTick, notified = 0;
    // A byte wakes the host. The bitmap generation, not a queued byte,
    // identifies the latest complete image. A full pipe never stalls UIKit.
    if (_notifyFD >= 0 && write(_notifyFD, "!", 1) == 1)
        notified = mach_absolute_time() * _msPerTick;
    fprintf(_drawLog, "%c,%.6f,%.6f,%.6f,%.6f\n", phase, received, displayed, published, notified);
    fflush(_drawLog);
}

- (void)startPublishingAt:(NSString *)path scale:(CGFloat)scale {
    if (_bitmap) return;
    NSString *log = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/draw.csv"];
    _drawLog = fopen(log.fileSystemRepresentation, "w");
    if (!_drawLog) abort();
    _push = [NSProcessInfo.processInfo.arguments containsObject:@"-whitPush"];
    if (_push) {
        NSString *fifo = [path.stringByDeletingPathExtension stringByAppendingPathExtension:@"ready"];
        // Keep a read end open across host startup and shutdown to avoid SIGPIPE.
        int notify = open(fifo.fileSystemRepresentation, O_RDWR | O_NONBLOCK | O_NOFOLLOW);
        if (notify >= 0) {
            struct stat st;
            if (!fstat(notify, &st) && S_ISFIFO(st.st_mode)) _notifyFD = notify;
            else close(notify);
        }
    }
    size_t w = lround(self.bounds.size.width * scale);
    size_t h = lround(self.bounds.size.height * scale);
    _mappedSize = sizeof(*_generation) + w*h*4;
    int fd = open(path.fileSystemRepresentation, O_CREAT | O_RDWR, 0600);
    if (fd < 0 || ftruncate(fd, _mappedSize)) abort();
    void *mapping = mmap(NULL, _mappedSize, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (mapping == MAP_FAILED) abort();
    _generation = mapping;
    atomic_init(_generation, 0);
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    _bitmap = CGBitmapContextCreate(_generation + 1, w, h, 8, w*4, space,
                                    kCGBitmapByteOrder32Big | kCGImageAlphaPremultipliedLast);
    CGColorSpaceRelease(space);
    if (!_bitmap) abort();
    // Top-left UIKit points to top-first RGBA rows in the shared bitmap.
    CGContextTranslateCTM(_bitmap, 0, h);
    CGContextScaleCTM(_bitmap, scale, -scale);
    [self setNeedsDisplay];
    [self publishView:0 received:0];
}

- (void)drawRect:(CGRect)rect {
    CGContextRef ctx = UIGraphicsGetCurrentContext();
    CGFloat w = self.bounds.size.width, h = self.bounds.size.height;
    [self.backgroundColor setFill];
    UIRectFill(self.bounds);
    [padColor(0x364156) setFill];
    for (CGFloat y = 16; y < h; y += 16) {
        for (CGFloat x = 16; x < w; x += 16) {
            CGContextFillEllipseInRect(ctx, CGRectMake(x - .8, y - .8, 1.6, 1.6));
        }
    }
    [padColor(0x536079) setStroke];
    CGContextSetLineWidth(ctx, .5);
    CGContextMoveToPoint(ctx, _point.x, 0);
    CGContextAddLineToPoint(ctx, _point.x, h);
    CGContextMoveToPoint(ctx, 0, _point.y);
    CGContextAddLineToPoint(ctx, w, _point.y);
    CGContextStrokePath(ctx);

    // Keep the readout clear of the finger, including near the top edge.
    CGFloat y = _point.y < 44 ? h - 36 : 12;
    [padColor(0x1F2A3E) setFill];
    [[UIBezierPath bezierPathWithRoundedRect:CGRectMake(12, y, 128, 24) cornerRadius:6] fill];
    NSString *xy = [NSString stringWithFormat:@"X %.3f   Y %.3f", _point.x / w, _point.y / h];
    NSDictionary *style = @{
        NSFontAttributeName: [UIFont monospacedSystemFontOfSize:11 weight:UIFontWeightMedium],
        NSForegroundColorAttributeName: padColor(0xD8DBE4)
    };
    CGSize size = [xy sizeWithAttributes:style];
    [xy drawAtPoint:CGPointMake(76 - size.width / 2, y + (24 - size.height) / 2)
     withAttributes:style];
    [_color setFill];
    CGContextFillEllipseInRect(ctx, CGRectMake(_point.x - 9, _point.y - 9, 18, 18));
#ifdef WHIT_STORIES_SMOKE
    [self traceMarker:'D'];
#endif
}

#ifdef WHIT_STORIES_SMOKE
- (void)traceMarker:(char)event {
    fprintf(_guest, "%c,%.6f,%.6f,%.6f\n", event, mach_absolute_time() * _msPerTick,
            _point.x / self.bounds.size.width, _point.y / self.bounds.size.height);
    fflush(_guest);
}
#endif

#ifdef WHIT_SESSION
- (void)redisplay {
#ifdef WHIT_STORIES_SMOKE
    [self traceMarker:'R'];
#endif
    [self setNeedsDisplay];
    [self.layer displayIfNeeded];
    [CATransaction flush];
}
#endif

- (void)updateMarker:(CGPoint)p phase:(char)phase received:(double)received {
    CGFloat w = self.bounds.size.width, h = self.bounds.size.height;
    _point = CGPointMake(MIN(w - 10, MAX(10, p.x)), MIN(h - 10, MAX(10, p.y)));
    _color = padColor((phase == 'E' || phase == 'C') ? 0xFF925C : 0x45F0AF);
#ifdef WHIT_TEST_REDRAW
    // Drop one invalidation in the first drag, after UIKit received the move.
    static unsigned moves;
    if (phase == 'M' && ++moves == 3) {
        [self traceMarker:'S'];
        return;
    }
#endif
    [self setNeedsDisplay];
    [self publishView:phase received:received];
}

- (void)record:(UITouch *)touch phase:(char)phase {
    double received = mach_absolute_time() * _msPerTick;
#ifdef WHIT_SESSION
    self.tracking = phase == 'B' || phase == 'M';
#endif
    CGPoint p = [touch locationInView:self];
    // Only the push variant moves the trace writes out of the critical path.
    if (_push) [self updateMarker:p phase:phase received:received];
    CGFloat w = self.bounds.size.width, h = self.bounds.size.height;
    // Log the contact itself. Only the drawn marker has a 10 pt inset.
    fprintf(_trace, "%c,%.6f,%.6f,%.6f\n", phase, touch.timestamp, p.x / w, p.y / h);
    fflush(_trace);
    fprintf(_guest, "%c,%.6f,%.6f,%.6f\n", phase, received, p.x / w, p.y / h);
    fflush(_guest);
    if (!_push) [self updateMarker:p phase:phase received:received];
}

- (void)touchesBegan:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'B']; }
- (void)touchesMoved:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'M']; }
- (void)touchesEnded:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'E']; }
- (void)touchesCancelled:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'C']; }
@end

#ifdef WHIT_STORIES
// Implemented in Stories.swift.
@interface NSObject (WhitStories)
+ (NSArray<NSDictionary<NSString *, NSString *> *> *)manifest;
+ (UIViewController *)controllerForStory:(NSString *)identifier;
@end
#endif

@interface LiveController : UIViewController
@end

@implementation LiveController {
    LivePad *_pad;
#ifdef WHIT_STORIES
    UIViewController *_component;
    NSString *_story;             // nil while the pad is on stage
    NSMutableString *_selection;  // an ID still arriving on the FIFO
#endif
#ifdef WHIT_SESSION
    dispatch_source_t _commands;
#endif
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = padColor(0xFF00FF);
#ifdef WHIT_STORIES
    [self publishStories];
#endif
    [self mountPad];
#ifdef WHIT_SESSION
    // No polling or service outside the fixture. Only a private FIFO in
    // the app container can request a replacement or redraw.
    NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/switch"];
    int fd = open(path.fileSystemRepresentation, O_RDWR | O_NONBLOCK | O_NOFOLLOW);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) || !S_ISFIFO(st.st_mode)) abort();
    _commands = dispatch_source_create(DISPATCH_SOURCE_TYPE_READ, fd, 0, dispatch_get_main_queue());
    __weak LiveController *owner = self;
    dispatch_source_set_event_handler(_commands, ^{
        char command;
        if (read(fd, &command, 1) != 1) return;
#ifdef WHIT_STORIES
        if ([owner readSelection:command]) return;
        if (command == '+') [owner remount];
#else
        if (command == '+') [owner mountPad];
#endif
        if (command == '!') [owner redisplayPad];
    });
    dispatch_source_set_cancel_handler(_commands, ^{ close(fd); });
    dispatch_resume(_commands);
#endif
}

#ifdef WHIT_STORIES
- (void)publishStories {
    NSMutableArray *stories = [NSMutableArray arrayWithObject:
        @{@"id": @"position-pad", @"title": @"Position pad", @"framework": @"UIKit"}];
    [stories addObjectsFromArray:[NSClassFromString(@"WhitStories") manifest]];
    NSData *json = [NSJSONSerialization dataWithJSONObject:stories options:0 error:NULL];
    NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/stories.json"];
    if (![json writeToFile:path options:NSDataWritingAtomic error:NULL]) abort();
}

// "@id\n" selects a story. The bridge writes it at once, so no other command
// can land inside it. Selecting the current story leaves its state alone.
- (BOOL)readSelection:(char)byte {
    if (byte == '@') {
        _selection = [NSMutableString new];
    } else if (!_selection) {
        return NO;
    } else if (byte != '\n') {
        [_selection appendFormat:@"%c", byte];
    } else {
        NSString *identifier = [_selection copy];
        _selection = nil;
        [self showStory:identifier];
    }
    return YES;
}

- (void)showStory:(NSString *)identifier {
    if (_pad.tracking || [identifier isEqual:_story ?: @"position-pad"]) return;
    UIViewController *next = [NSClassFromString(@"WhitStories") controllerForStory:identifier];
    if (!next && ![identifier isEqual:@"position-pad"]) return;
    [self removeComponent];
    if (!next) return [self mountPad];
    _story = identifier;
    [self mountComponent:next];
}

- (void)remount {
    NSString *story = _story;
    if (!story) return [self mountPad];
    [self removeComponent];
    [self showStory:story];
}

- (void)removeComponent {
    [_component willMoveToParentViewController:nil];
    [_component.view removeFromSuperview];
    [_component removeFromParentViewController];
    _component = nil;
    _story = nil;
}

- (void)mountComponent:(UIViewController *)component {
    [_pad removeFromSuperview];
    _pad = nil;
    mounts++;
    _component = component;
    [self addChildViewController:component];
    component.view.frame = CGRectMake(0, 0, 320, 192);
    [self.view addSubview:component.view];
    [component didMoveToParentViewController:self];
    [self.view setNeedsLayout];
    sessionState();
}
#endif

#ifdef WHIT_SESSION
- (void)redisplayPad { [_pad redisplay]; }

- (void)dealloc { if (_commands) dispatch_source_cancel(_commands); }
#endif

- (void)mountPad {
#ifdef WHIT_SESSION
    if (_pad.tracking) return;
    [_pad removeFromSuperview];
    _pad = nil;
    mounts++;
#endif
    _pad = [[LivePad alloc] initWithFrame:CGRectMake(0, 0, 320, 192)];
    [self.view addSubview:_pad];
#ifdef WHIT_SESSION
    [self.view setNeedsLayout];
    sessionState();
#endif
}

- (BOOL)prefersStatusBarHidden { return YES; }

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    UIScreen *screen = self.view.window.windowScene.screen;
    if (!screen) return;
    CGFloat scale = screen.scale;
    CGRect bounds = self.view.bounds;
    UIView *stage = _pad;
#ifdef WHIT_STORIES
    if (_component) stage = _component.view;
#endif
    stage.center = CGPointMake(round(CGRectGetMidX(bounds) * scale) / scale,
                               round(CGRectGetMidY(bounds) * scale) / scale);
    CGRect crop = [stage convertRect:stage.bounds toCoordinateSpace:screen.coordinateSpace];
    NSString *geometry = [NSString stringWithFormat:@"%ld %ld %ld %ld %ld %ld\n",
        lround(screen.bounds.size.width * scale), lround(screen.bounds.size.height * scale),
        lround(crop.origin.x * scale), lround(crop.origin.y * scale),
        lround(crop.size.width * scale), lround(crop.size.height * scale)];
    NSString *file = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/geometry.txt"];
    if ([NSProcessInfo.processInfo.arguments containsObject:@"-whitView"])
        [_pad startPublishingAt:[file stringByAppendingString:@".rgba"] scale:scale];
    if (![geometry writeToFile:file atomically:YES encoding:NSUTF8StringEncoding error:NULL]) abort();
}
@end
