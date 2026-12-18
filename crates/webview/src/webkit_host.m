#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include "login_visibility.h"

// Match the session's login-page wait so silent redirects stay in the background.
static const int64_t LoginVisibilityDelay = 15 * NSEC_PER_SEC;

// All WebKit objects and IPC responses are confined to the main thread.
static void sendMessage(NSDictionary *message) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:message options:0 error:nil];
    if (!data) return;
    fwrite(data.bytes, 1, data.length, stdout);
    fputc('\n', stdout);
    fflush(stdout);
}

static BOOL appURL(NSURL *url, NSString *app) {
    NSURLComponents *parts = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:NO];
    if (![parts.scheme.lowercaseString isEqual:@"https"] || parts.user || parts.password || parts.port)
        return NO;
    NSString *host = parts.host.lowercaseString;
    if ([host hasSuffix:@".mcas.ms"]) host = [host substringToIndex:host.length - 8];
    if ([app isEqual:@"teams"])
        return [host isEqual:@"teams.cloud.microsoft"] || [host isEqual:@"teams.microsoft.com"];
    return [app isEqual:@"teams-personal"] && [host isEqual:@"teams.live.com"];
}

static NSString *jsString(NSString *value) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:value
        options:NSJSONWritingFragmentsAllowed error:nil];
    return [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
}

static BOOL identityURL(NSURL *url) {
    NSURLComponents *parts = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:NO];
    if (![parts.scheme.lowercaseString isEqual:@"https"] || parts.user || parts.password || parts.port)
        return NO;
    NSSet *hosts = [NSSet setWithArray:@[@"login.microsoftonline.com", @"login.live.com",
        @"account.live.com", @"login.microsoft.com", @"login.windows.net",
        @"device.login.microsoftonline.com"]];
    return [hosts containsObject:parts.host.lowercaseString];
}

@interface TeamsView : NSObject <WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler, NSWindowDelegate> {
    LoginVisibility _loginVisibility;
    BOOL _manualWindow;
}
@property(nonatomic, strong) WKWebView *view;
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic, copy) NSString *app;
@property(nonatomic, strong) NSMutableDictionary<NSString *, NSString *> *scripts;
@property(nonatomic, strong) NSMutableSet<NSString *> *bindings;
@property(nonatomic, strong) NSMutableArray<NSWindow *> *popups;
@property(nonatomic) NSUInteger document;
- (instancetype)initWithApp:(NSString *)app store:(WKWebsiteDataStore *)store;
- (void)command:(NSDictionary *)request;
@end

@implementation TeamsView
- (instancetype)initWithApp:(NSString *)app store:(WKWebsiteDataStore *)store {
    if ((self = [super init])) {
        _app = app;
        _scripts = [NSMutableDictionary dictionary];
        _bindings = [NSMutableSet set];
        _popups = [NSMutableArray array];
        WKWebViewConfiguration *config = [WKWebViewConfiguration new];
        config.websiteDataStore = store;
        // WKWebView omits Safari's version tokens by default. Teams uses them
        // when choosing its WebKit-compatible browser path.
        NSBundle *safari = [NSBundle bundleWithPath:@"/Applications/Safari.app"];
        NSString *version = [safari objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
        if (!version.length) {
            NSOperatingSystemVersion os = NSProcessInfo.processInfo.operatingSystemVersion;
            version = [NSString stringWithFormat:@"%ld.%ld", (long)os.majorVersion, (long)os.minorVersion];
        }
        config.applicationNameForUserAgent = [NSString stringWithFormat:@"Version/%@ Safari/605.1.15", version];
        [config.userContentController addScriptMessageHandler:self name:@"rustyTeams"];
        _view = [[WKWebView alloc] initWithFrame:NSMakeRect(0, 0, 1100, 800) configuration:config];
        _view.navigationDelegate = self;
        _view.UIDelegate = self;
        _window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 1100, 800)
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskResizable | NSWindowStyleMaskMiniaturizable
            backing:NSBackingStoreBuffered defer:NO];
        _window.title = @"Rusty Teams — Sign in";
        _window.contentView = _view;
        _window.delegate = self;
        [_window center];
    }
    return self;
}

- (NSString *)bindingSource:(NSString *)name {
    return [NSString stringWithFormat:
        @"globalThis[%@] = payload => window.webkit.messageHandlers.rustyTeams.postMessage({name:%@,payload:String(payload)});",
        jsString(name), jsString(name)];
}

- (NSString *)guard:(NSString *)source {
    NSString *condition = [_app isEqual:@"teams"]
        ? @"location.origin === 'https://teams.cloud.microsoft' || location.origin === 'https://teams.microsoft.com' || location.origin === 'https://teams.cloud.microsoft.mcas.ms' || location.origin === 'https://teams.microsoft.com.mcas.ms'"
        : @"location.origin === 'https://teams.live.com'";
    return [NSString stringWithFormat:@"if (%@) {\n%@\n}\n", condition, source];
}

- (void)updateScripts {
    WKUserContentController *controller = _view.configuration.userContentController;
    [controller removeAllUserScripts];
    for (NSString *name in _bindings) {
        WKUserScript *script = [[WKUserScript alloc] initWithSource:[self guard:[self bindingSource:name]]
            injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES];
        [controller addUserScript:script];
    }
    for (NSString *key in _scripts) {
        WKUserScript *script = [[WKUserScript alloc] initWithSource:[self guard:_scripts[key]]
            injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES];
        [controller addUserScript:script];
    }
}

- (void)reply:(NSDictionary *)request result:(id)result {
    sendMessage(@{@"id":request[@"id"], @"result":result ?: [NSNull null]});
}
- (void)fail:(NSDictionary *)request {
    sendMessage(@{@"id":request[@"id"], @"error":@"WebKit command failed or page is unavailable"});
}

- (void)evaluate:(NSString *)source request:(NSDictionary *)request binding:(BOOL)binding {
    if (!appURL(_view.URL, _app)) { [self fail:request]; return; }
    NSUInteger document = _document;
    // Native compilation avoids requiring the page's CSP to permit JavaScript eval.
    NSString *origins = [_app isEqual:@"teams"]
        ? @"location.origin === 'https://teams.cloud.microsoft' || location.origin === 'https://teams.microsoft.com' || location.origin === 'https://teams.cloud.microsoft.mcas.ms' || location.origin === 'https://teams.microsoft.com.mcas.ms'"
        : @"location.origin === 'https://teams.live.com'";
    NSString *expression = [source stringByTrimmingCharactersInSet:
        [NSCharacterSet whitespaceAndNewlineCharacterSet]];
    while ([expression hasSuffix:@";"]) expression = [expression substringToIndex:expression.length - 1];
    NSString *guarded = [NSString stringWithFormat:
        @"if (!(%@)) throw new Error('Untrusted origin'); return await (\n%@\n);", origins, expression];
    [_view callAsyncJavaScript:guarded
        arguments:@{} inFrame:nil inContentWorld:WKContentWorld.pageWorld
        completionHandler:^(id value, NSError *error) {
            if (error || document != self.document || !appURL(self.view.URL, self.app)) {
                [self fail:request]; return;
            }
            if (binding) { [self reply:request result:@{}]; return; }
            id result = value ?: [NSNull null];
            if (![NSJSONSerialization isValidJSONObject:@[result]]) { [self fail:request]; return; }
            [self reply:request result:@{@"result":@{@"value":result}}];
        }];
}

- (void)msalCookies:(NSDictionary *)request update:(BOOL)update {
    if (![_app isEqual:@"teams"] || !appURL(_view.URL, _app)) { [self fail:request]; return; }
    NSUInteger document = _document;
    WKHTTPCookieStore *store = _view.configuration.websiteDataStore.httpCookieStore;
    [store getAllCookies:^(NSArray<NSHTTPCookie *> *cookies) {
        if (document != self.document || !appURL(self.view.URL, self.app)) { [self fail:request]; return; }
        NSMutableArray *keys = [NSMutableArray array];
        for (NSHTTPCookie *cookie in cookies) {
            if (![cookie.name isEqual:@"msal.cache.encryption"]) continue;
            NSString *domain = cookie.domain;
            NSString *host = [domain hasPrefix:@"."] ? [domain substringFromIndex:1] : domain;
            NSURL *url = [NSURL URLWithString:[NSString stringWithFormat:@"https://%@/", host]];
            if (!appURL(url, self.app)) continue;
            [keys addObject:cookie];
        }
        if (!update) {
            NSMutableArray *result = [NSMutableArray array];
            for (NSHTTPCookie *cookie in keys) {
                [result addObject:@{@"name":cookie.name, @"value":cookie.value,
                    @"domain":cookie.domain, @"path":cookie.path ?: @"/",
                    @"secure":@(cookie.secure), @"httpOnly":@(cookie.HTTPOnly),
                    @"session":@(cookie.sessionOnly)}];
            }
            [self reply:request result:@{@"cookies":result}];
            return;
        }
        NSArray *parameters = request[@"params"][@"cookies"];
        if (![parameters isKindOfClass:NSArray.class]) { [self fail:request]; return; }
        NSMutableArray *replacements = [NSMutableArray array];
        for (NSDictionary *param in parameters) {
            if (![param isKindOfClass:NSDictionary.class] || ![param[@"name"] isEqual:@"msal.cache.encryption"] ||
                ![param[@"expires"] isKindOfClass:NSNumber.class]) { [self fail:request]; return; }
            NSString *domain = param[@"domain"];
            if (!domain && [param[@"url"] isKindOfClass:NSString.class])
                domain = [NSURL URLWithString:param[@"url"]].host;
            NSHTTPCookie *match = nil;
            for (NSHTTPCookie *cookie in keys) {
                if ([cookie.domain isEqual:domain] && [cookie.path isEqual:(param[@"path"] ?: @"/")] &&
                    [cookie.value isEqual:param[@"value"]]) { match = cookie; break; }
            }
            if (!match) { [self fail:request]; return; }
            NSMutableDictionary *properties = [match.properties mutableCopy];
            [properties removeObjectForKey:NSHTTPCookieMaximumAge];
            properties[NSHTTPCookieExpires] = [NSDate dateWithTimeIntervalSince1970:[param[@"expires"] doubleValue]];
            NSHTTPCookie *replacement = [NSHTTPCookie cookieWithProperties:properties];
            if (!replacement) { [self fail:request]; return; }
            [replacements addObject:replacement];
        }
        dispatch_group_t group = dispatch_group_create();
        for (NSHTTPCookie *cookie in replacements) {
            dispatch_group_enter(group);
            [store setCookie:cookie completionHandler:^{ dispatch_group_leave(group); }];
        }
        dispatch_group_notify(group, dispatch_get_main_queue(), ^{ [self reply:request result:@{}]; });
    }];
}

- (void)command:(NSDictionary *)request {
    NSString *method = request[@"method"];
    NSDictionary *params = request[@"params"];
    if ([method isEqual:@"Login.show"]) {
        if (identityURL(_view.URL)) {
            login_visibility_enter(&_loginVisibility);
            login_visibility_requested(&_loginVisibility);
            [NSApp activateIgnoringOtherApps:YES];
            [_window makeKeyAndOrderFront:nil];
        } else if (appURL(_view.URL, _app)) {
            // Let the user inspect or change the current account in Teams itself.
            _manualWindow = YES;
            [NSApp activateIgnoringOtherApps:YES];
            [_window makeKeyAndOrderFront:nil];
        }
        [self reply:request result:@{}];
    } else if ([method isEqual:@"Login.verified"]) {
        if (appURL(_view.URL, _app)) {
            login_visibility_confirm(&_loginVisibility);
        }
        [self reply:request result:@{}];
    } else if ([method isEqual:@"Runtime.enable"] || [method isEqual:@"Runtime.disable"] ||
        [method isEqual:@"Page.enable"] || [method isEqual:@"Page.disable"]) {
        [self reply:request result:@{}];
    } else if ([method isEqual:@"Runtime.evaluate"]) {
        if (![params[@"expression"] isKindOfClass:NSString.class]) { [self fail:request]; return; }
        [self evaluate:params[@"expression"] request:request binding:NO];
    } else if ([method isEqual:@"Runtime.addBinding"]) {
        NSString *name = params[@"name"];
        if (![name isKindOfClass:NSString.class] || name.length > 256 || !name.length ||
            !appURL(_view.URL, _app)) { [self fail:request]; return; }
        [_bindings addObject:name];
        [self updateScripts];
        NSString *source = [NSString stringWithFormat:@"(() => { %@ return true; })()", [self bindingSource:name]];
        [self evaluate:source request:request binding:YES];
    } else if ([method isEqual:@"Page.addScriptToEvaluateOnNewDocument"]) {
        NSString *source = params[@"source"];
        if (![source isKindOfClass:NSString.class]) { [self fail:request]; return; }
        NSString *identifier = NSUUID.UUID.UUIDString;
        _scripts[identifier] = source;
        [self updateScripts];
        [self reply:request result:@{@"identifier":identifier}];
    } else if ([method isEqual:@"Page.removeScriptToEvaluateOnNewDocument"]) {
        if ([params[@"identifier"] isKindOfClass:NSString.class]) [_scripts removeObjectForKey:params[@"identifier"]];
        [self updateScripts];
        [self reply:request result:@{}];
    } else if ([method isEqual:@"Storage.getCookies"] || [method isEqual:@"Storage.setCookies"]) {
        [self msalCookies:request update:[method isEqual:@"Storage.setCookies"]];
    } else if ([method isEqual:@"Page.navigate"] || [method isEqual:@"Page.reload"]) {
        NSURL *url = [method isEqual:@"Page.reload"] ? _view.URL : [NSURL URLWithString:params[@"url"] ?: @""];
        if (!appURL(url, _app)) { [self fail:request]; return; }
        [_view loadRequest:[NSURLRequest requestWithURL:url]];
        [self reply:request result:@{}];
    } else {
        [self fail:request];
    }
}

- (void)userContentController:(WKUserContentController *)controller
      didReceiveScriptMessage:(WKScriptMessage *)message {
    if (!message.frameInfo.mainFrame || ![message.body isKindOfClass:NSDictionary.class]) return;
    WKSecurityOrigin *origin = message.frameInfo.securityOrigin;
    NSURL *url = [NSURL URLWithString:[NSString stringWithFormat:@"%@://%@%@",
        origin.protocol, origin.host, origin.port ? [NSString stringWithFormat:@":%ld", (long)origin.port] : @""]];
    if (!appURL(url, _app) || !appURL(_view.URL, _app)) return;
    NSString *name = message.body[@"name"], *payload = message.body[@"payload"];
    if (![name isKindOfClass:NSString.class] || ![_bindings containsObject:name] ||
        ![payload isKindOfClass:NSString.class]) return;
    sendMessage(@{@"event":@"binding", @"app":_app, @"name":name, @"payload":payload});
}

- (void)webView:(WKWebView *)webView didCommitNavigation:(WKNavigation *)navigation {
    if (webView != _view) return;
    _document++;
    NSURL *current = webView.URL;
    NSString *url = appURL(current, _app) ? current.absoluteString :
        [NSString stringWithFormat:@"%@://%@/", current.scheme ?: @"", current.host ?: @""];
    sendMessage(@{@"event":@"navigation", @"app":_app, @"url":url});
    if (appURL(current, _app)) {
        login_visibility_leave(&_loginVisibility);
        if (!_manualWindow) [_window orderOut:nil];
    } else if (identityURL(current)) {
        BOOL entered = login_visibility_enter(&_loginVisibility);
        if (_manualWindow) {
            _manualWindow = NO;
            login_visibility_requested(&_loginVisibility);
        } else if (entered) {
            uint64_t generation = _loginVisibility.generation;
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, LoginVisibilityDelay), dispatch_get_main_queue(), ^{
                if (!identityURL(self.view.URL) || !login_visibility_show(&self->_loginVisibility, generation)) return;
                [NSApp activateIgnoringOtherApps:YES];
                [self.window makeKeyAndOrderFront:nil];
            });
        }
    } else {
        login_visibility_leave(&_loginVisibility);
    }
}
- (void)webView:(WKWebView *)webView didStartProvisionalNavigation:(WKNavigation *)navigation {
    if (webView != _view) return;
    _document++;
}
- (WKWebView *)webView:(WKWebView *)webView
    createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
    forNavigationAction:(WKNavigationAction *)action windowFeatures:(WKWindowFeatures *)features {
    NSURL *url = action.request.URL;
    BOOL blank = [url.absoluteString isEqual:@"about:blank"] &&
        (appURL(webView.URL, _app) || identityURL(webView.URL));
    if (!blank && !appURL(url, _app) && !identityURL(url)) return nil;
    WKWebView *popup = [[WKWebView alloc] initWithFrame:NSMakeRect(0, 0, 700, 700) configuration:configuration];
    popup.navigationDelegate = self;
    popup.UIDelegate = self;
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 700, 700)
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskResizable
        backing:NSBackingStoreBuffered defer:NO];
    window.title = @"Rusty Teams — Sign in";
    window.contentView = popup;
    window.delegate = self;
    [_popups addObject:window];
    [window center];
    [NSApp activateIgnoringOtherApps:YES];
    [window makeKeyAndOrderFront:nil];
    return popup;
}
- (void)webViewDidClose:(WKWebView *)webView {
    NSWindow *window = webView.window;
    if ([_popups containsObject:window]) {
        [_popups removeObject:window];
        [window close];
    }
}
- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)action
    decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    NSURL *url = action.request.URL;
    BOOL allowed = [url.scheme.lowercaseString isEqual:@"https"] || [url.absoluteString isEqual:@"about:blank"];
    BOOL topLevel = !action.targetFrame || action.targetFrame.mainFrame;
    if (topLevel && allowed && ![url.absoluteString isEqual:@"about:blank"] &&
        !appURL(url, _app) && !identityURL(url)) {
        if (action.navigationType == WKNavigationTypeLinkActivated)
            [[NSWorkspace sharedWorkspace] openURL:url];
        else
            sendMessage(@{@"event":@"blocked", @"app":_app});
        decisionHandler(WKNavigationActionPolicyCancel);
        return;
    }
    decisionHandler(allowed ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}
- (BOOL)windowShouldClose:(NSWindow *)sender {
    if ([_popups containsObject:sender]) {
        [_popups removeObject:sender];
        return YES;
    }
    if (identityURL(_view.URL)) login_visibility_dismiss(&_loginVisibility);
    _manualWindow = NO;
    [sender orderOut:nil];
    return NO;
}
@end

int rusty_teams_webkit_host(const char *identifier) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) {
            NSUUID *uuid = [[NSUUID alloc] initWithUUIDString:[NSString stringWithUTF8String:identifier]];
            if (!uuid) return 1;
            [NSApplication sharedApplication];
            [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
            WKWebsiteDataStore *store = [WKWebsiteDataStore dataStoreForIdentifier:uuid];
            NSMutableDictionary<NSString *, TeamsView *> *views = [NSMutableDictionary dictionary];
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                char *line = NULL;
                size_t capacity = 0;
                ssize_t size;
                while ((size = getline(&line, &capacity, stdin)) != -1) {
                    NSData *data = [NSData dataWithBytes:line length:size];
                    id parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
                    if (![parsed isKindOfClass:NSDictionary.class]) continue;
                    NSDictionary *request = parsed;
                    dispatch_async(dispatch_get_main_queue(), ^{
                        NSString *app = request[@"app"], *method = request[@"method"];
                        if (![app isEqual:@"teams"] && ![app isEqual:@"teams-personal"]) return;
                        if (!request[@"id"] || ![method isKindOfClass:NSString.class]) return;
                        TeamsView *view = views[app];
                        if ([method isEqual:@"ensure"]) {
                            if (!view) {
                                view = [[TeamsView alloc] initWithApp:app store:store];
                                views[app] = view;
                                NSString *url = [app isEqual:@"teams"] ? @"https://teams.cloud.microsoft/" : @"https://teams.live.com/";
                                [view.view loadRequest:[NSURLRequest requestWithURL:[NSURL URLWithString:url]]];
                            }
                            [view reply:request result:@{}];
                        } else if (view) {
                            [view command:request];
                        } else {
                            sendMessage(@{@"id":request[@"id"], @"error":@"WebKit view is unavailable"});
                        }
                    });
                }
                free(line);
                dispatch_async(dispatch_get_main_queue(), ^{ [NSApp terminate:nil]; });
            });
            sendMessage(@{@"event":@"ready"});
            [NSApp run];
            return 0;
        }
        return 1;
    }
}

int rusty_teams_webkit_remove(const char *identifier) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) {
            NSUUID *uuid = [[NSUUID alloc] initWithUUIDString:[NSString stringWithUTF8String:identifier]];
            if (!uuid) return 1;
            [NSApplication sharedApplication];
            [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
            // Initialize WebKit's UI process before calling the store removal API.
            static WKWebView *bootstrap;
            bootstrap = [[WKWebView alloc] initWithFrame:NSZeroRect configuration:[WKWebViewConfiguration new]];
            [WKWebsiteDataStore removeDataStoreForIdentifier:uuid completionHandler:^(NSError *error) {
                exit(error ? 1 : 0);
            }];
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{ exit(1); });
            [NSApp run];
            return 1;
        }
        return 1;
    }
}
