import AVFoundation
import Darwin
import Photos
import Tauri
import UIKit

private struct LibraryArgs: Decodable {
    let root: String
    let key: String
    let offset: Int?
    let limit: Int?
}

final class SharedLibrary: NSObject, UIDocumentPickerDelegate {
    private var pending: Invoke?
    private let queue = DispatchQueue(label: "com.qiphon.autobackup.library")

    func pick(_ invoke: Invoke, from host: UIViewController?) {
        guard let host = host, host.presentedViewController == nil, pending == nil else {
            invoke.reject("请先关闭其他窗口")
            return
        }
        pending = invoke
        let picker = UIDocumentPickerViewController(documentTypes: ["public.folder"], in: .open)
        picker.delegate = self
        host.present(picker, animated: true)
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        pending?.resolve([:])
        pending = nil
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        defer { pending = nil }
        guard let url = urls.first, url.startAccessingSecurityScopedResource() else {
            pending?.reject("文件夹访问被拒绝")
            return
        }
        defer { url.stopAccessingSecurityScopedResource() }
        do {
            let data = try url.bookmarkData(options: .minimalBookmark, includingResourceValuesForKeys: nil, relativeTo: nil)
            pending?.resolve(["key": data.base64EncodedString(), "name": url.lastPathComponent])
        } catch { pending?.reject("无法保留文件夹授权") }
    }

    private func withDirectory(_ args: LibraryArgs, _ body: (URL, URL) throws -> Void) throws {
        var stale = false
        guard let data = Data(base64Encoded: args.root) else { throw CocoaError(.fileReadNoPermission) }
        let url = try URL(resolvingBookmarkData: data, options: [], relativeTo: nil, bookmarkDataIsStale: &stale)
        guard url.startAccessingSecurityScopedResource() else { throw CocoaError(.fileReadNoPermission) }
        defer { url.stopAccessingSecurityScopedResource() }
        let root = url.resolvingSymlinksInPath().standardizedFileURL
        let item = args.key.isEmpty ? root : root.appendingPathComponent(args.key).standardizedFileURL
        guard item.pathComponents.starts(with: root.pathComponents),
              item.resolvingSymlinksInPath().path == item.path else { throw CocoaError(.fileReadNoPermission) }
        try body(root, item)
    }

    // PhotoKit restricts these fetches to assets the user currently allows.
    // Resolve local originals on a worker queue, never download an entire iCloud library.
    private func localURL(_ asset: PHAsset) -> URL? {
        let ready = DispatchSemaphore(value: 0)
        var url: URL?
        let options = PHContentEditingInputRequestOptions()
        options.isNetworkAccessAllowed = false
        let request = asset.requestContentEditingInput(with: options) { input, _ in
            url = asset.mediaType == .video ? (input?.audiovisualAsset as? AVURLAsset)?.url : input?.fullSizeImageURL
            ready.signal()
        }
        if ready.wait(timeout: .now() + 2) == .timedOut {
            asset.cancelContentEditingInputRequest(request)
            return nil
        }
        return url
    }

    private func row(_ file: URL, key: String, video: Bool = false) -> [String: Any]? {
        guard let props = try? file.resourceValues(forKeys: [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey]),
              props.isSymbolicLink != true, props.isRegularFile == true || props.isDirectory == true else { return nil }
        return ["key": key, "name": file.lastPathComponent, "bytes": props.isDirectory == true ? 0 : (props.fileSize ?? 0),
                "folder": props.isDirectory == true, "video": video]
    }

    func list(_ invoke: Invoke) {
        queue.async {
            do {
                let args = try invoke.parseArgs(LibraryArgs.self)
                let start = max(0, args.offset ?? 0)
                // PhotoKit resolves local URLs individually. Keep the first page small.
                let limit = min(args.root == "album" ? 12 : 60, args.limit ?? 60)
                var items = [[String: Any]]()
                var count = 0
                if args.root == "album" {
                    let options = PHFetchOptions()
                    options.sortDescriptors = [NSSortDescriptor(key: "creationDate", ascending: false)]
                    options.predicate = NSPredicate(format: "mediaType == %d OR mediaType == %d",
                        PHAssetMediaType.image.rawValue, PHAssetMediaType.video.rawValue)
                    let results = PHAsset.fetchAssets(with: options)
                    count = results.count
                    for i in start..<max(start, min(start + limit, count)) {
                        let asset = results.object(at: i)
                        if let url = self.localURL(asset),
                           var row = self.row(url, key: asset.localIdentifier, video: asset.mediaType == .video) {
                            row["thumbnail"] = true
                            items.append(row)
                        }
                    }
                } else {
                    try self.withDirectory(args) { root, directory in
                        let files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
                            .sorted { $0.lastPathComponent < $1.lastPathComponent }
                        count = files.count
                        for url in files.dropFirst(start).prefix(limit) {
                            let key = url.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
                            if let row = self.row(url, key: key) { items.append(row) }
                        }
                    }
                }
                var result: JsonObject = ["items": items]
                if start + limit < count { result["next"] = start + limit }
                invoke.resolve(result)
            } catch { invoke.reject("无法读取共享目录") }
        }
    }

    func thumbnail(_ invoke: Invoke) {
        queue.async {
            guard let args = try? invoke.parseArgs(LibraryArgs.self), args.root == "album",
                  let asset = PHAsset.fetchAssets(withLocalIdentifiers: [args.key], options: nil).firstObject
            else { invoke.reject("无法访问相册"); return }
            let options = PHImageRequestOptions()
            options.isSynchronous = true
            options.resizeMode = .exact
            options.isNetworkAccessAllowed = false
            PHImageManager.default().requestImage(for: asset, targetSize: CGSize(width: 1024, height: 1024),
                contentMode: .aspectFit, options: options) { image, _ in
                guard let data = image?.jpegData(compressionQuality: 0.82), data.count <= 1024 * 1024
                else { invoke.reject("无法读取缩略图"); return }
                invoke.resolve(["jpeg": data.base64EncodedString()])
            }
        }
    }

    func open(_ invoke: Invoke) {
        queue.async {
            do {
                let args = try invoke.parseArgs(LibraryArgs.self)
                var fd: Int32 = -1
                if args.root == "album" {
                    guard let asset = PHAsset.fetchAssets(withLocalIdentifiers: [args.key], options: nil).firstObject,
                          let url = self.localURL(asset) else { throw CocoaError(.fileReadNoPermission) }
                    fd = Darwin.open(url.path, O_RDONLY | O_CLOEXEC)
                } else {
                    try self.withDirectory(args) { _, file in
                        fd = Darwin.open(file.path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC)
                    }
                }
                guard fd >= 0 else { throw CocoaError(.fileReadNoPermission) }
                invoke.resolve(["fd": Int(fd)])
            } catch { invoke.reject("无法打开共享文件") }
        }
    }
}
