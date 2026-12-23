#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#import <stdio.h>
#import <unistd.h>

static NSString *const BlockedResources =
    @"[{\"trigger\":{\"url-filter\":\".*\",\"resource-type\":[\"image\",\"media\",\"font\"]},"
    @"\"action\":{\"type\":\"block\"}}]";

@interface KilPage : NSObject <WKNavigationDelegate, WKUIDelegate>
@property (nonatomic, strong) WKWebView *view;
@property (nonatomic) BOOL finished;
@property (nonatomic, strong) NSString *lastText;
@property (nonatomic) NSInteger stable;
@property (nonatomic, strong) NSString *failure;
@end

@implementation KilPage

- (void)fail:(NSError *)error or:(NSString *)fallback {
    self.failure = error.localizedDescription ?: fallback;
}

- (void)webView:(WKWebView *)view didFinishNavigation:(WKNavigation *)navigation {
    self.finished = YES;
}

- (void)webView:(WKWebView *)view
    didFailNavigation:(WKNavigation *)navigation
            withError:(NSError *)error {
    [self fail:error or:@"The page failed"];
}

- (void)webView:(WKWebView *)view
    didFailProvisionalNavigation:(WKNavigation *)navigation
                       withError:(NSError *)error {
    [self fail:error or:@"The page could not be reached"];
}

- (WKWebView *)webView:(WKWebView *)view
    createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
               forNavigationAction:(WKNavigationAction *)action
                    windowFeatures:(WKWindowFeatures *)features {
    return nil;
}

- (void)webView:(WKWebView *)view
    decidePolicyForNavigationAction:(WKNavigationAction *)action
                    decisionHandler:(void (^)(WKNavigationActionPolicy))handler {
    NSString *scheme = action.request.URL.scheme.lowercaseString;
    BOOL web = [scheme isEqualToString:@"http"] || [scheme isEqualToString:@"https"];
    BOOL download = NO;
    if (@available(macOS 11.3, *)) {
        download = action.shouldPerformDownload;
    }
    handler(web && !download ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)webView:(WKWebView *)view
    decidePolicyForNavigationResponse:(WKNavigationResponse *)response
                      decisionHandler:(void (^)(WKNavigationResponsePolicy))handler {
    handler(response.canShowMIMEType ? WKNavigationResponsePolicyAllow
                                     : WKNavigationResponsePolicyCancel);
}

- (void)webView:(WKWebView *)view
    runJavaScriptAlertPanelWithMessage:(NSString *)message
                       initiatedByFrame:(WKFrameInfo *)frame
                      completionHandler:(void (^)(void))completionHandler {
    completionHandler();
}

- (void)webView:(WKWebView *)view
    runJavaScriptConfirmPanelWithMessage:(NSString *)message
                         initiatedByFrame:(WKFrameInfo *)frame
                        completionHandler:(void (^)(BOOL))completionHandler {
    completionHandler(NO);
}

- (void)webView:(WKWebView *)view
    runJavaScriptTextInputPanelWithPrompt:(NSString *)prompt
                              defaultText:(NSString *)text
                         initiatedByFrame:(WKFrameInfo *)frame
                        completionHandler:(void (^)(NSString *))completionHandler {
    completionHandler(nil);
}

@end

static BOOL pump(NSDate *deadline, BOOL (^done)(void)) {
    while (!done()) {
        if ([NSDate.date compare:deadline] != NSOrderedAscending) {
            return NO;
        }
        [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode
                                 beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.05]];
        usleep(1000);
    }
    return YES;
}

static id evaluate(WKWebView *view, NSString *script, NSDate *deadline) {
    __block id value = nil;
    __block BOOL answered = NO;
    [view evaluateJavaScript:script
           completionHandler:^(id result, NSError *error) {
               value = result;
               answered = YES;
           }];
    pump(deadline, ^{ return answered; });
    return value;
}

static NSString *snapshot(WKWebView *view, NSString *path, NSDate *deadline) {
    WKSnapshotConfiguration *configuration = [WKSnapshotConfiguration new];
    configuration.rect = view.bounds;
    configuration.snapshotWidth = @(view.bounds.size.width);
    __block NSData *image = nil;
    __block NSError *failure = nil;
    [view takeSnapshotWithConfiguration:configuration
                      completionHandler:^(NSImage *drawn, NSError *error) {
                          if (!drawn) {
                              failure = error;
                              return;
                          }
                          NSBitmapImageRep *rep =
                              [NSBitmapImageRep imageRepWithData:drawn.TIFFRepresentation];
                          image = [rep representationUsingType:NSBitmapImageFileTypePNG
                                                   properties:@{}];
                      }];
    if (!pump(deadline, ^{ return (BOOL)(image != nil || failure != nil); })) {
        return @"The snapshot took too long";
    }
    if (!image) {
        return failure.localizedDescription ?: @"The snapshot failed";
    }
    if (![image writeToFile:path atomically:YES]) {
        return @"Could not save the snapshot";
    }
    return nil;
}

static NSString *render(NSString *address, NSString *agent, NSString *png, double seconds) {
    NSURL *url = [NSURL URLWithString:address];
    if (!url) {
        return @"The address is not a URL";
    }
    NSString *scheme = url.scheme.lowercaseString;
    if (!([scheme isEqualToString:@"http"] || [scheme isEqualToString:@"https"])) {
        return @"Only http and https pages are rendered";
    }
    if (!(seconds > 0)) {
        seconds = 40;
    }
    [NSApplication.sharedApplication setActivationPolicy:NSApplicationActivationPolicyAccessory];
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:seconds];

    WKWebViewConfiguration *configuration = [WKWebViewConfiguration new];
    configuration.websiteDataStore = [WKWebsiteDataStore nonPersistentDataStore];
    configuration.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    configuration.defaultWebpagePreferences.allowsContentJavaScript = YES;
    configuration.applicationNameForUserAgent = agent;

    NSURL *cache = [NSURL fileURLWithPath:[NSTemporaryDirectory()
                                            stringByAppendingPathComponent:
                                                [NSString stringWithFormat:@"killi-webkit-%d",
                                                                           getpid()]]];
    __block WKContentRuleList *rules = nil;
    __block NSError *rulesFailure = nil;
    [[WKContentRuleListStore storeWithURL:cache]
        compileContentRuleListForIdentifier:@"killi-page"
                     encodedContentRuleList:BlockedResources
                           completionHandler:^(WKContentRuleList *list, NSError *error) {
                               rules = list;
                               rulesFailure = error;
                           }];
    if (!pump(deadline, ^{ return (BOOL)(rules != nil || rulesFailure != nil); })) {
        return @"Loading the content rules took too long";
    }
    if (!rules) {
        return rulesFailure.localizedDescription ?: @"Could not load the content rules";
    }
    [configuration.userContentController addContentRuleList:rules];
    [[NSFileManager defaultManager] removeItemAtURL:cache error:NULL];

    KilPage *page = [KilPage new];
    WKWebView *view = [[WKWebView alloc] initWithFrame:NSMakeRect(0, 0, 1280, 900)
                                        configuration:configuration];
    view.navigationDelegate = page;
    view.UIDelegate = page;
    page.view = view;
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 1280, 900)
                                                  styleMask:NSWindowStyleMaskBorderless
                                                    backing:NSBackingStoreBuffered
                                                      defer:NO];
    window.contentView = view;
    window.releasedWhenClosed = NO;

    [view loadRequest:[NSURLRequest requestWithURL:url]];
    while (!page.failure) {
        if (!pump(deadline, ^{ return (BOOL)(page.finished || page.failure != nil); })) {
            page.failure = @"The page did not finish in time";
            break;
        }
        id length = evaluate(view, @"document.body ? String(document.body.innerText.length) : ''",
                             deadline);
        usleep(300000);
        if (![length isKindOfClass:NSString.class]) {
            length = @"";
        }
        if ([length isEqual:page.lastText]) {
            page.stable += 1;
        } else {
            page.stable = 0;
            page.lastText = length;
        }
        if (page.stable >= 3) {
            break;
        }
        if ([NSDate.date compare:deadline] != NSOrderedAscending) {
            page.failure = @"The page did not settle in time";
        }
    }
    if (page.failure) {
        return page.failure;
    }
    if (png) {
        return snapshot(view, png, deadline);
    }
    NSString *html = evaluate(view, @"document.documentElement.outerHTML", deadline);
    if (![html isKindOfClass:NSString.class]) {
        return @"Could not read the page";
    }
    NSData *text = [html dataUsingEncoding:NSUTF8StringEncoding];
    fwrite(text.bytes, 1, text.length, stdout);
    fflush(stdout);
    return nil;
}

int KilWebPage(const char *address, const char *agent, const char *png, double seconds,
               char *error, size_t errorLength) {
    @autoreleasepool {
        NSString *failure = nil;
        @try {
            failure = render([NSString stringWithUTF8String:address],
                             [NSString stringWithUTF8String:agent ?: "killi"],
                             png ? [NSString stringWithUTF8String:png] : nil, seconds);
        } @catch (NSException *exception) {
            failure = exception.reason ?: @"WebKit failed";
        }
        if (!failure) {
            return 0;
        }
        if (error && errorLength) {
            snprintf(error, errorLength, "%s", failure.UTF8String);
        }
        return 1;
    }
}
