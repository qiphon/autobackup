import Foundation
import Tauri
import UIKit
import WebKit

enum Camera360Policy {
    private static let hosts: Set<String> = [
        "my.jia.360.cn", "login.360.cn", "passport.360.cn", "i.360.cn", "captcha.360.cn"
    ]

    static func allowed(_ url: URL?) -> Bool {
        guard let url = url, let host = url.host?.lowercased() else { return false }
        return url.scheme == "https" && (url.port == nil || url.port == 443)
            && url.user == nil && url.password == nil && hosts.contains(host)
    }

    // The provider can set Q/T before finishing SMS verification.
    static func listed(_ url: URL?) -> Bool {
        guard allowed(url), let url = url, url.host?.lowercased() == "my.jia.360.cn",
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return false }
        return ["/web/mylist", "/web/mylist/"].contains(parts.percentEncodedPath.lowercased())
    }

    static func session(_ cookies: [HTTPCookie]) -> String? {
        let names = ["Q", "T", "jia_web_sid", "sid"]
        var fields: [String: String] = [:]
        for cookie in cookies.sorted(by: { $0.path.count > $1.path.count }) {
            guard names.contains(cookie.name), fields[cookie.name] == nil,
                  ["my.jia.360.cn", ".my.jia.360.cn", ".jia.360.cn", ".360.cn"].contains(cookie.domain.lowercased()),
                  ["/", "/web", "/web/", "/web/myList"].contains(cookie.path),
                  cookie.expiresDate.map({ $0 > Date() }) ?? true,
                  !cookie.value.isEmpty, cookie.value.utf8.allSatisfy({ (33...126).contains($0) && $0 != 59 })
            else { continue }
            fields[cookie.name] = cookie.value
        }
        guard fields["Q"] != nil || fields["T"] != nil else { return nil }
        let header = names.compactMap { name in fields[name].map { name + "=" + $0 } }.joined(separator: "; ")
        return header.utf8.count <= 16384 ? header : nil
    }
}

final class Camera360Login: UIViewController, WKNavigationDelegate {
    private let web: WKWebView
    private let confirm = UIButton(type: .system)
    private let hint = UILabel()
    private var pending: Invoke?
    private var timeout: DispatchWorkItem?
    private let deadline = Date().addingTimeInterval(300)

    init(invoke: Invoke, desktopAgent: String) {
        pending = invoke
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.preferredContentMode = .desktop
        config.ignoresViewportScaleLimits = true
        web = WKWebView(frame: .zero, configuration: config)
        super.init(nibName: nil, bundle: nil)
        web.customUserAgent = desktopAgent
        modalPresentationStyle = .fullScreen
    }

    required init?(coder: NSCoder) { return nil }

    deinit {
        timeout?.cancel()
        pending?.reject("360 登录未完成", code: "cancelled")
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        hint.text = "在 360 官方网页完成验证。看到设备列表后，点「完成登录」允许 AutoBackup 访问摄像机。"
        hint.numberOfLines = 0
        hint.font = .preferredFont(forTextStyle: .footnote)
        hint.setContentCompressionResistancePriority(.required, for: .vertical)
        let cancel = UIButton(type: .system)
        cancel.setTitle("取消", for: .normal)
        cancel.addTarget(self, action: #selector(cancelLogin), for: .touchUpInside)
        confirm.setTitle("完成登录", for: .normal)
        confirm.addTarget(self, action: #selector(approve), for: .touchUpInside)
        confirm.isEnabled = false
        let actions = UIStackView(arrangedSubviews: [cancel, confirm])
        actions.distribution = .fillEqually
        let stack = UIStackView(arrangedSubviews: [hint, web, actions])
        stack.axis = .vertical
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        let safe = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 12),
            stack.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -12),
            stack.topAnchor.constraint(equalTo: safe.topAnchor, constant: 8),
            stack.bottomAnchor.constraint(equalTo: safe.bottomAnchor),
            actions.heightAnchor.constraint(equalToConstant: 48)
        ])
        let expiry = DispatchWorkItem { [weak self] in self?.finish("timeout") }
        timeout = expiry
        DispatchQueue.main.asyncAfter(deadline: .now() + 300, execute: expiry)
        web.navigationDelegate = self
        web.load(URLRequest(url: URL(string: "https://my.jia.360.cn/")!))
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isBeingDismissed || presentingViewController == nil { finish("cancelled") }
    }

    @objc private func cancelLogin() { finish("cancelled") }

    @objc private func approve() {
        guard Date() < deadline else { finish("timeout"); return }
        guard pending != nil, confirm.isEnabled, !web.isLoading, Camera360Policy.listed(web.url) else { return }
        confirm.isEnabled = false
        web.configuration.websiteDataStore.httpCookieStore.getAllCookies { [weak self] cookies in
            guard let self = self, self.pending != nil else { return }
            guard Date() < self.deadline else { self.finish("timeout"); return }
            guard !self.web.isLoading, Camera360Policy.listed(self.web.url) else { return }
            guard let header = Camera360Policy.session(cookies) else {
                self.hint.text = "请先完成 360 账号验证，再点「完成登录」。"
                self.confirm.isEnabled = true
                return
            }
            self.finish(cookie: header)
        }
    }

    private func finish(_ reason: String = "cancelled", cookie: String? = nil) {
        guard let invoke = pending else { return }
        pending = nil
        timeout?.cancel()
        web.navigationDelegate = nil
        web.stopLoading()
        let store = web.configuration.websiteDataStore
        store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast) {}
        if presentingViewController != nil && !isBeingDismissed { dismiss(animated: true) }
        if let cookie = cookie { invoke.resolve(["cookie": cookie]) }
        else { invoke.reject("360 登录未完成", code: reason) }
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard action.targetFrame != nil, Camera360Policy.allowed(action.request.url) else {
            decisionHandler(.cancel)
            return
        }
        if action.targetFrame?.isMainFrame == true { confirm.isEnabled = false }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        guard let http = response.response as? HTTPURLResponse, Camera360Policy.allowed(http.url),
              http.statusCode < 400, response.canShowMIMEType else {
            decisionHandler(.cancel)
            if response.isForMainFrame { finish("unavailable") }
            return
        }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        confirm.isEnabled = Camera360Policy.listed(webView.url)
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                 withError error: Error) {
        if (error as NSError).code != NSURLErrorCancelled { finish("unavailable") }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        if (error as NSError).code != NSURLErrorCancelled { finish("unavailable") }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { finish("unavailable") }
}
