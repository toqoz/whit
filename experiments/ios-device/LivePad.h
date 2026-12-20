#import <UIKit/UIKit.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>

static UIColor *padColor(unsigned rgb) {
    return [UIColor colorWithRed:((rgb >> 16) & 255) / 255.0
                           green:((rgb >> 8) & 255) / 255.0
                            blue:(rgb & 255) / 255.0 alpha:1];
}

@interface LivePad : UIView
@end

@implementation LivePad {
    CGPoint _point;
    UIColor *_color;
    FILE *_trace;
}

- (instancetype)initWithFrame:(CGRect)frame {
    if ((self = [super initWithFrame:frame])) {
        _point = CGPointMake(CGRectGetMidX(self.bounds), CGRectGetMidY(self.bounds));
        _color = padColor(0x659FFF);
        self.backgroundColor = padColor(0x101725);
        NSString *file = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/touches.csv"];
        _trace = fopen(file.fileSystemRepresentation, "w");
        if (!_trace) abort();
    }
    return self;
}

- (void)dealloc {
    if (_trace) fclose(_trace);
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
}

- (void)record:(UITouch *)touch phase:(char)phase {
    CGPoint p = [touch locationInView:self];
    CGFloat w = self.bounds.size.width, h = self.bounds.size.height;
    // Log the contact itself. Only the drawn marker has a 10 pt inset.
    fprintf(_trace, "%c,%.6f,%.6f,%.6f\n", phase, touch.timestamp,
            MIN(1, MAX(0, p.x / w)), MIN(1, MAX(0, p.y / h)));
    fflush(_trace);
    _point = CGPointMake(MIN(w - 10, MAX(10, p.x)), MIN(h - 10, MAX(10, p.y)));
    _color = padColor((phase == 'E' || phase == 'C') ? 0xFF925C : 0x45F0AF);
    [self setNeedsDisplay];
}

- (void)touchesBegan:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'B']; }
- (void)touchesMoved:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'M']; }
- (void)touchesEnded:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'E']; }
- (void)touchesCancelled:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'C']; }
@end

@interface LiveController : UIViewController
@end

@implementation LiveController {
    LivePad *_pad;
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = padColor(0xFF00FF);
    _pad = [[LivePad alloc] initWithFrame:CGRectMake(0, 0, 320, 192)];
    [self.view addSubview:_pad];
}

- (BOOL)prefersStatusBarHidden { return YES; }

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    UIScreen *screen = self.view.window.windowScene.screen;
    if (!screen) return;
    CGFloat scale = screen.scale;
    CGRect bounds = self.view.bounds;
    _pad.center = CGPointMake(round(CGRectGetMidX(bounds) * scale) / scale,
                              round(CGRectGetMidY(bounds) * scale) / scale);
    CGRect crop = [_pad convertRect:_pad.bounds toCoordinateSpace:screen.coordinateSpace];
    NSString *geometry = [NSString stringWithFormat:@"%ld %ld %ld %ld %ld %ld\n",
        lround(screen.bounds.size.width * scale), lround(screen.bounds.size.height * scale),
        lround(crop.origin.x * scale), lround(crop.origin.y * scale),
        lround(crop.size.width * scale), lround(crop.size.height * scale)];
    NSString *file = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/geometry.txt"];
    if (![geometry writeToFile:file atomically:YES encoding:NSUTF8StringEncoding error:NULL]) abort();
}
@end
