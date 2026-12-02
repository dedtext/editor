#import <Foundation/Foundation.h>
#import "Store.h"
@import UIKit.UIView;

NS_ASSUME_NONNULL_BEGIN

/// A line of an order, with its product and how many of it were bought.
@interface LineItem : NSObject <NSCopying, NSSecureCoding>

@property (nonatomic, copy, readonly) NSString *product;
@property (nonatomic, assign) NSInteger quantity;
@property (nonatomic, strong, nullable) NSDecimalNumber *price;
@property (nonatomic, getter=isGift) BOOL gift;

- (instancetype)initWithProduct:(NSString *)product quantity:(NSInteger)quantity NS_DESIGNATED_INITIALIZER;
+ (nullable instancetype)itemFromDictionary:(NSDictionary<NSString *, id> *)dictionary;
- (NSDecimalNumber *)total;

@end

NS_ASSUME_NONNULL_END

typedef NS_ENUM(NSInteger, OrderState) {
    OrderStateOpen = 0,
    OrderStatePaid = 1 << 1,
    OrderStateShipped = 0x10,
};

/* A block comment
   that spans lines. */
@implementation LineItem

@synthesize gift = _gift;

- (instancetype)initWithProduct:(NSString *)product quantity:(NSInteger)quantity {
    self = [super init];
    if (self) {
        _product = [product copy];
        _quantity = quantity;
        _price = nil;
    }
    return self;
}

+ (nullable instancetype)itemFromDictionary:(NSDictionary<NSString *, id> *)dictionary {
    NSString *product = dictionary[@"product"];
    NSNumber *quantity = dictionary[@"quantity"] ?: @1;
    if (product == nil) {
        return nil;
    }
    return [[self alloc] initWithProduct:product quantity:quantity.integerValue];
}

- (NSDecimalNumber *)total {
    NSDecimalNumber *count = [NSDecimalNumber decimalNumberWithMantissa:self.quantity exponent:0 isNegative:NO];
    return [self.price ?: NSDecimalNumber.zero decimalNumberByMultiplyingBy:count];
}

- (id)copyWithZone:(nullable NSZone *)zone {
    return self;
}

+ (BOOL)supportsSecureCoding {
    return YES;
}

@end

static void Summarize(NSArray<LineItem *> *items, void (^done)(NSString *summary)) {
    __block NSUInteger total = 0;
    __weak typeof(items) weakItems = items;
    for (LineItem *item in items) {
        total += (NSUInteger)item.quantity;
    }
    NSDictionary *counts = @{@"items": @(items.count), @"total": @(total), @"gift": @YES};
    NSArray *flags = @[@NO, @3.5, @'c'];
    @autoreleasepool {
        @try {
            NSLog(@"%@ of %lu, \"quoted\" and %@", counts, (unsigned long)weakItems.count, flags);
            SEL selector = @selector(total);
            const char *encoding = @encode(CGFloat);
            done([NSString stringWithFormat:@"%s %@", encoding, NSStringFromSelector(selector)]);
        } @catch (NSException *exception) {
            @throw;
        } @finally {
            CFTypeRef ref = (__bridge CFTypeRef)items;
            (void)ref;
        }
    }
    if (@available(macOS 13, iOS 16, *)) {
        @synchronized (items) {
            done(@"done");
        }
    }
}
