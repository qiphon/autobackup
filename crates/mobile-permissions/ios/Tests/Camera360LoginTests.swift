import Foundation
import XCTest
@testable import PermissionsPlugin

final class Camera360LoginTests: XCTestCase {
    func testOnlyOfficialHTTPSOrigins() {
        XCTAssertTrue(Camera360Policy.allowed(URL(string: "https://my.jia.360.cn/")))
        XCTAssertTrue(Camera360Policy.allowed(URL(string: "https://login.360.cn:443/verify")))
        for url in [
            "http://my.jia.360.cn/", "https://my.jia.360.cn:444/",
            "https://my.jia.360.cn.example.com/", "https://example.com@my.jia.360.cn/",
            "https://my.jia.360.cn@example.com/", "https://unknown.360.cn/",
            "file:///web/myList", "javascript:alert(1)"
        ] {
            XCTAssertFalse(Camera360Policy.allowed(URL(string: url)), url)
        }
    }

    func testWaitForDeviceListAfterTwoFactorVerification() {
        XCTAssertTrue(Camera360Policy.listed(URL(string: "https://my.jia.360.cn/web/myList?foo=1")))
        for url in [
            "https://my.jia.360.cn/verify?next=/web/myList",
            "https://my.jia.360.cn/web/myList/verify", "https://login.360.cn/web/myList",
            "https://my.jia.360.cn/#/web/myList"
        ] {
            XCTAssertFalse(Camera360Policy.listed(URL(string: url)), url)
        }
    }

    func testOnlyRelevantSessionCookiesReachRust() throws {
        func item(_ name: String, _ value: String, _ domain: String, _ path: String) throws -> HTTPCookie {
            try XCTUnwrap(HTTPCookie(properties: [.name: name, .value: value, .domain: domain, .path: path]))
        }
        let cookies = try [
            item("Q", "fallback", ".360.cn", "/"),
            item("Q", "specific==", "my.jia.360.cn", "/web"),
            item("T", "test", "my.jia.360.cn", "/web/myList"),
            item("sid", "ignored", "my.jia.360.cn", "/web/verify"),
            item("sid", "ignored", "login.360.cn", "/"),
            item("sid", "ignored", "360.cn.example.org", "/"),
            item("analytics", "ignored", "my.jia.360.cn", "/")
        ]
        XCTAssertEqual(Camera360Policy.session(cookies), "Q=specific==; T=test")
        XCTAssertNil(Camera360Policy.session([]))
        XCTAssertNil(Camera360Policy.session([try item("sid", "example", "my.jia.360.cn", "/")]))
    }
}
