import Tauri
import UIKit
import WebKit

final class BrowserViewController: UIViewController, WKNavigationDelegate, WKUIDelegate {
    private let address: URL
    private let downloads: Channel
    private let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())

    init(address: URL, downloads: Channel) {
        self.address = address
        self.downloads = downloads
        super.init(nibName: nil, bundle: nil)
        modalPresentationStyle = .fullScreen
    }

    required init?(coder: NSCoder) { return nil }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let toolbar = UIToolbar()
        toolbar.items = [
            UIBarButtonItem(title: "后退", style: .plain, target: self, action: #selector(back)),
            UIBarButtonItem(title: "刷新", style: .plain, target: self, action: #selector(reload)),
            UIBarButtonItem(barButtonSystemItem: .flexibleSpace, target: nil, action: nil),
            UIBarButtonItem(title: "关闭", style: .done, target: self, action: #selector(close))
        ]
        let layout = UIStackView(arrangedSubviews: [toolbar, web])
        layout.axis = .vertical
        layout.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(layout)
        let safe = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            layout.topAnchor.constraint(equalTo: safe.topAnchor),
            layout.leadingAnchor.constraint(equalTo: safe.leadingAnchor),
            layout.trailingAnchor.constraint(equalTo: safe.trailingAnchor),
            layout.bottomAnchor.constraint(equalTo: safe.bottomAnchor),
            toolbar.heightAnchor.constraint(equalToConstant: 44)
        ])
        web.navigationDelegate = self
        web.uiDelegate = self
        web.load(URLRequest(url: address))
    }

    @objc private func back() { web.goBack() }
    @objc private func reload() { web.reload() }
    @objc private func close() { dismiss(animated: true) }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let scheme = action.request.url?.scheme
        guard scheme == "http" || scheme == "https" else {
            decisionHandler(.cancel)
            return
        }
        if #available(iOS 14.5, *), action.shouldPerformDownload,
           action.request.httpMethod == "GET", let url = action.request.url {
            enqueue(url, name: nil)
            decisionHandler(.cancel)
            return
        }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, decidePolicyFor navigation: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        guard let response = navigation.response as? HTTPURLResponse,
              let url = response.url, navigation.isForMainFrame else {
            decisionHandler(.allow)
            return
        }
        let disposition = response.value(forHTTPHeaderField: "Content-Disposition") ?? ""
        if !navigation.canShowMIMEType || disposition.lowercased().hasPrefix("attachment") {
            enqueue(url, name: response.suggestedFilename)
            decisionHandler(.cancel)
        } else {
            decisionHandler(.allow)
        }
    }

    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if action.targetFrame == nil { webView.load(action.request) }
        return nil
    }

    private func enqueue(_ url: URL, name: String?) {
        guard let host = url.host?.lowercased() else { return }
        web.configuration.websiteDataStore.httpCookieStore.getAllCookies { [downloads] cookies in
            let path = url.path.isEmpty ? "/" : url.path
            let matching = cookies.filter { cookie in
                let domain = cookie.domain.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "."))
                let domainMatches = host == domain || (cookie.domain.hasPrefix(".") && host.hasSuffix("." + domain))
                let pathMatches = path == cookie.path || path.hasPrefix(cookie.path.hasSuffix("/") ? cookie.path : cookie.path + "/")
                return domainMatches && pathMatches && (!cookie.isSecure || url.scheme == "https")
                    && (cookie.expiresDate.map { $0 > Date() } ?? true)
            }
            let headers = HTTPCookie.requestHeaderFields(with: matching)
            var payload: [String: String] = ["url": url.absoluteString]
            payload["name"] = name
            payload["cookie"] = headers["Cookie"]
            try? downloads.send(payload)
        }
    }
}
