import Photos
import Tauri
import UIKit

final class PermissionsPlugin: Plugin {
    private func mediaStatus() -> PHAuthorizationStatus {
        if #available(iOS 14, *) {
            return PHPhotoLibrary.authorizationStatus(for: .readWrite)
        }
        return PHPhotoLibrary.authorizationStatus()
    }

    @objc func status(_ invoke: Invoke) {
        DispatchQueue.main.async {
            let authorization = self.mediaStatus()
            let media: String
            if #available(iOS 14, *), authorization == .limited {
                media = "limited"
            } else if authorization == .authorized {
                media = "granted"
            } else if authorization == .notDetermined {
                media = "prompt"
            } else if authorization == .restricted {
                media = "restricted"
            } else {
                media = "denied"
            }
            let refresh = UIApplication.shared.backgroundRefreshStatus
            let background = refresh == .available ? "available" :
                (refresh == .restricted ? "restricted" : "disabled")
            invoke.resolve(["media": media, "background": background])
        }
    }

    @objc func requestMedia(_ invoke: Invoke) {
        DispatchQueue.main.async {
            let authorization = self.mediaStatus()
            if authorization == .notDetermined {
                let complete: (PHAuthorizationStatus) -> Void = { _ in self.status(invoke) }
                if #available(iOS 14, *) {
                    PHPhotoLibrary.requestAuthorization(for: .readWrite, handler: complete)
                } else {
                    PHPhotoLibrary.requestAuthorization(complete)
                }
            } else if authorization == .denied {
                self.openSettings(invoke)
            } else {
                self.status(invoke)
            }
        }
    }

    @objc func openSettings(_ invoke: Invoke) {
        DispatchQueue.main.async {
            guard let url = URL(string: UIApplication.openSettingsURLString) else {
                invoke.reject("系统无法打开应用设置")
                return
            }
            UIApplication.shared.open(url) { opened in
                if opened { self.status(invoke) }
                else { invoke.reject("系统无法打开应用设置") }
            }
        }
    }
}

@_cdecl("init_plugin_autobackup_permissions")
public func initPlugin() -> Plugin {
    PermissionsPlugin()
}
