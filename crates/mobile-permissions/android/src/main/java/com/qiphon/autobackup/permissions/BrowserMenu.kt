package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.Dialog
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.view.Gravity
import android.view.inputmethod.EditorInfo
import android.webkit.WebView
import android.widget.*
import app.tauri.annotation.InvokeArg

@InvokeArg
class BookmarkArgs {
    lateinit var action: String
    lateinit var address: String
}

internal object Bookmarks {
    fun edit(host: Activity, action: String = "list", address: String = ""): List<String> {
        val prefs = host.getSharedPreferences("browser", 0)
        val list = org.json.JSONArray(prefs.getString("urls", "[]") ?: "[]")
        val urls = (0 until list.length()).map { list.getString(it) }.toMutableList()
        if (action == "list") return urls
        urls.remove(address)
        val uri = Uri.parse(address)
        if (action == "add" && uri.scheme in listOf("https","http") && !uri.host.isNullOrBlank() && uri.userInfo == null) {
            urls.add(0, address)
        }
        prefs.edit().putString("urls", org.json.JSONArray(urls).toString()).apply()
        return urls
    }
}

@InvokeArg
class ProgressArgs {
    lateinit var badge: String
    lateinit var summary: String
    lateinit var notice: String
}

internal class BrowserMenu(private val host: Activity, private val web: WebView, private val browser: Dialog) {
    private val green = Color.parseColor("#105442")
    private fun dp(n: Int) = (n * host.resources.displayMetrics.density).toInt()
    private fun tile(color: Int, radius: Int) = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(radius).toFloat()
    }
    private val status = TextView(host).apply {
        setTextColor(green)
        textSize = 14f
        setPadding(0, dp(14), 0, dp(12))
        text = "文件会保存到下载目录"
    }
    private var panel: Dialog? = null
    private lateinit var button: Button

    fun attach(control: Button) {
        button = control
        control.apply {
            text = "•••"
            contentDescription = "浏览器操作"
            setTextColor(Color.WHITE)
            textSize = 17f
            background = tile(green, 32)
            setPadding(0, 0, 0, 0)
            layoutParams = FrameLayout.LayoutParams(dp(58), dp(58))
            elevation = dp(7).toFloat()
            setOnClickListener { show() }
        }
    }
    fun close() { panel?.dismiss() }

    fun update(data: ProgressArgs) {
        button.text = data.badge.ifEmpty { "•••" }
        button.textSize = if (data.badge.isEmpty()) 17f else 13f
        button.contentDescription = "浏览器操作 " + data.summary
        status.text = listOf(data.summary, data.notice).filter { it.isNotEmpty() }.joinToString("\n")
        if (data.notice.isNotEmpty()) Toast.makeText(host, data.notice, Toast.LENGTH_SHORT).show()
    }

    private fun show() {
        if (panel != null) return
        val sheet = Dialog(host, android.R.style.Theme_Material_Light_Dialog_NoActionBar)
        panel = sheet
        val body = LinearLayout(host).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(20), dp(20), dp(24))
            background = tile(Color.WHITE, 24)
        }
        body.addView(TextView(host).apply {
            text = "浏览器操作"
            textSize = 20f
            setTextColor(green)
            setTypeface(typeface, android.graphics.Typeface.BOLD)
            setPadding(0, 0, 0, dp(16))
        })
        val address = EditText(host).apply {
            setSingleLine(true)
            inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_VARIATION_URI
            imeOptions = EditorInfo.IME_ACTION_GO
            setText(web.url.orEmpty())
            setSelectAllOnFocus(true)
            hint = "输入网址"
            textSize = 16f
            setTextColor(Color.BLACK)
            background = tile(Color.parseColor("#EFF5F2"), 14)
            setPadding(dp(12), 0, dp(12), 0)
        }
        fun go() {
            val raw = address.text.toString().trim()
            val url = if ("://" in raw) raw else "https://$raw"
            val uri = Uri.parse(url).normalizeScheme()
            val domain = uri.host.orEmpty().lowercase().trimEnd('.')
            if (uri.scheme !in listOf("https", "http") || domain.isBlank() || uri.userInfo != null ||
                url.any { it.isWhitespace() || it == '\\' } ||
                domain in listOf("tauri.localhost", "ipc.localhost", "asset.localhost") ||
                (domain in listOf("localhost", "127.0.0.1", "[::1]") && uri.port == 1420)) {
                address.error = "请输入有效的 HTTP 或 HTTPS 网址"
                return
            }
            web.loadUrl(uri.toString())
            sheet.dismiss()
        }
        address.setOnEditorActionListener { _, action, _ ->
            if (action == EditorInfo.IME_ACTION_GO) { go(); true } else false
        }
        fun action(title: String, primary: Boolean = false, run: () -> Unit) = Button(host).apply {
            text = title
            textSize = 15f
            setTextColor(if (primary) Color.WHITE else green)
            background = tile(if (primary) green else Color.parseColor("#E5F2ED"), 14)
            setPadding(0, 0, 0, 0)
            setOnClickListener { run() }
        }
        body.addView(LinearLayout(host).apply {
            addView(address, LinearLayout.LayoutParams(0, dp(50), 1f))
            addView(action("前往", true) { go() }, LinearLayout.LayoutParams(dp(68), dp(50)).apply { leftMargin = dp(8) })
        })
        body.addView(status)
        body.addView(LinearLayout(host).apply {
            fun item(name: String, enabled: Boolean = true, click: () -> Unit) {
                val btn = action(name) { sheet.dismiss(); click() }
                btn.isEnabled = enabled
                if (!enabled) btn.alpha = .45f
                addView(btn, LinearLayout.LayoutParams(0, dp(48), 1f).apply { marginEnd = dp(5) })
            }
            item("后退", web.canGoBack()) { web.goBack() }
            item("前进", web.canGoForward()) { web.goForward() }
            item("刷新") { web.reload() }
            item("收起") {}
        })
        val current = web.url.orEmpty()
        fun showBookmarks() {
            val urls = Bookmarks.edit(host)
            if (urls.isEmpty()) {
                Toast.makeText(host, "暂无书签", Toast.LENGTH_SHORT).show()
                return
            }
            android.app.AlertDialog.Builder(host).setTitle("我的书签")
                .setItems(urls.toTypedArray()) { _, index ->
                    address.setText(urls[index])
                    go()
                }.show()
        }
        body.addView(LinearLayout(host).apply {
            val saved = current in Bookmarks.edit(host)
            addView(action(if (saved) "移除书签" else "收藏当前页") {
                val list = Bookmarks.edit(host, if (saved) "remove" else "add", current)
                sheet.dismiss()
                Toast.makeText(host, if (saved) "已移除书签" else if (current in list) "已添加书签" else "此页面无法收藏", Toast.LENGTH_SHORT).show()
            }, LinearLayout.LayoutParams(0, dp(48), 1f).apply { marginEnd = dp(6) })
            addView(action("我的书签") { showBookmarks() }, LinearLayout.LayoutParams(0, dp(48), 1f))
        }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(8) })
        body.addView(action("退出浏览器", true) { sheet.dismiss(); browser.dismiss() },
            LinearLayout.LayoutParams(-1, dp(50)).apply { topMargin = dp(12) })
        sheet.setContentView(ScrollView(host).apply { addView(body) })
        sheet.setOnDismissListener { body.removeView(status); panel = null }
        sheet.setCanceledOnTouchOutside(true)
        sheet.window?.apply {
            setGravity(Gravity.BOTTOM)
            setBackgroundDrawableResource(android.R.color.transparent)
            setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE or
                android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN)
        }
        sheet.show()
        sheet.window?.setLayout(-1, -2)
    }
}
