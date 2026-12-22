#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include <dispatch/dispatch.h>
#include <math.h>

static BOOL messengerURLAllowed(NSURL *url) {
    NSURLComponents *parts = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:NO];
    if (![parts.scheme.lowercaseString isEqualToString:@"https"] || parts.user || parts.password || parts.port)
        return NO;
    NSString *host = parts.host.lowercaseString;
    if (!host) return NO;
    NSSet *hosts = [NSSet setWithArray:@[@"facebook.com", @"www.facebook.com",
        @"m.facebook.com", @"web.facebook.com", @"accountscenter.facebook.com",
        @"messenger.com", @"www.messenger.com"]];
    return [hosts containsObject:host];
}

@interface RustyMessengerView : NSObject <WKNavigationDelegate, WKUIDelegate>
@property(nonatomic, strong) WKWebView *webView;
@property(nonatomic, weak) NSView *parent;
@end

@implementation RustyMessengerView
- (instancetype)initWithParent:(NSView *)parent profile:(NSUUID *)profile {
    if ((self = [super init])) {
        _parent = parent;
        WKWebViewConfiguration *config = [WKWebViewConfiguration new];
        config.websiteDataStore = [WKWebsiteDataStore dataStoreForIdentifier:profile];
        _webView = [[WKWebView alloc] initWithFrame:NSZeroRect configuration:config];
        _webView.navigationDelegate = self;
        _webView.UIDelegate = self;
        _webView.hidden = YES;
        [parent addSubview:_webView];
        [_webView loadRequest:[NSURLRequest requestWithURL:
            [NSURL URLWithString:@"https://www.facebook.com/messages/"]]];
    }
    return self;
}

- (void)webView:(WKWebView *)webView
    decidePolicyForNavigationAction:(WKNavigationAction *)action
    decisionHandler:(void (^)(WKNavigationActionPolicy))handler {
    handler(!action.shouldPerformDownload && messengerURLAllowed(action.request.URL)
        ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (WKWebView *)webView:(WKWebView *)webView
    createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
    forNavigationAction:(WKNavigationAction *)action windowFeatures:(WKWindowFeatures *)features {
    // No new windows in the first version. This also prevents external app launches.
    return nil;
}

- (void)webView:(WKWebView *)webView
    decidePolicyForNavigationResponse:(WKNavigationResponse *)response
    decisionHandler:(void (^)(WKNavigationResponsePolicy))handler {
    handler(response.canShowMIMEType && messengerURLAllowed(response.response.URL)
        ? WKNavigationResponsePolicyAllow : WKNavigationResponsePolicyCancel);
}
@end

static void restoreParentFocus(RustyMessengerView *view) {
    NSView *parent = view.parent;
    NSResponder *responder = parent.window.firstResponder;
    if (parent && [responder isKindOfClass:NSView.class]) {
        NSView *focused = (NSView *)responder;
        if (focused == view.webView || [focused isDescendantOf:view.webView])
            [parent.window makeFirstResponder:parent];
    }
}

void *rusty_messenger_open(void *parent_pointer, const char *profile_string) {
    if (!NSThread.isMainThread || !parent_pointer || !profile_string) return NULL;
    NSUUID *profile = [[NSUUID alloc] initWithUUIDString:[NSString stringWithUTF8String:profile_string]];
    if (!profile) return NULL;
    RustyMessengerView *view = [[RustyMessengerView alloc] initWithParent:(__bridge NSView *)parent_pointer
        profile:profile];
    return (__bridge_retained void *)view;
}

void rusty_messenger_place(void *pointer, double x, double y, double width, double height, bool visible) {
    if (!NSThread.isMainThread || !pointer) return;
    RustyMessengerView *view = (__bridge RustyMessengerView *)pointer;
    NSView *parent = view.parent;
    if (!parent || !isfinite(x) || !isfinite(y) || !isfinite(width) || !isfinite(height)) return;
    if (width < 0 || height < 0) return;
    CGFloat originY = parent.isFlipped ? y : NSHeight(parent.bounds) - y - height;
    view.webView.frame = NSMakeRect(x, originY, width, height);
    BOOL hidden = !visible || width == 0 || height == 0;
    if (hidden) restoreParentFocus(view);
    view.webView.hidden = hidden;
}

void rusty_messenger_close(void *pointer) {
    if (!pointer) return;
    RustyMessengerView *view = (__bridge_transfer RustyMessengerView *)pointer;
    void (^closeView)(void) = ^{
        restoreParentFocus(view);
        [view.webView stopLoading];
        view.webView.navigationDelegate = nil;
        view.webView.UIDelegate = nil;
        [view.webView removeFromSuperview];
    };
    if (NSThread.isMainThread) closeView();
    else dispatch_async(dispatch_get_main_queue(), closeView);
}
