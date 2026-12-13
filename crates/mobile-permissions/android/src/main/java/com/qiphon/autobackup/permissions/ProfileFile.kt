package com.qiphon.autobackup.permissions

import android.content.Context
import android.net.Uri
import app.tauri.annotation.InvokeArg
import app.tauri.plugin.JSObject
import java.io.ByteArrayOutputStream
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.PBEKeySpec
import javax.crypto.spec.SecretKeySpec
import org.json.JSONObject

@InvokeArg
class ProfileArgs {
    lateinit var action: String
    lateinit var password: String
    lateinit var folder: String
    var includeLogin = false
}

internal object ProfileFile {
    private val magic = "ABPROFILE1".toByteArray()
    private const val limit = 256 * 1024

    private fun crypt(mode: Int, password: String, salt: ByteArray, nonce: ByteArray, body: ByteArray): ByteArray {
        require(password.length >= 10)
        val spec = PBEKeySpec(password.toCharArray(), salt, 600000, 256)
        val key = try {
            SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).encoded
        } finally { spec.clearPassword() }
        try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(mode, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
            cipher.updateAAD(magic)
            return cipher.doFinal(body)
        } finally { key.fill(0) }
    }

    fun encrypt(password: String, body: ByteArray): ByteArray {
        val random = SecureRandom()
        val salt = ByteArray(16).also { random.nextBytes(it) }
        val nonce = ByteArray(12).also { random.nextBytes(it) }
        val bytes = magic + salt + nonce + crypt(Cipher.ENCRYPT_MODE, password, salt, nonce, body)
        require(bytes.size <= limit)
        return bytes
    }

    fun decrypt(password: String, bytes: ByteArray): ByteArray {
        val start = magic.size
        require(bytes.size in (start + 44)..limit && bytes.copyOf(start).contentEquals(magic))
        return crypt(Cipher.DECRYPT_MODE, password, bytes.copyOfRange(start, start + 16),
            bytes.copyOfRange(start + 16, start + 28), bytes.copyOfRange(start + 28, bytes.size))
    }

    fun transfer(c: Context, uri: Uri, args: ProfileArgs): JSObject {
        require(uri.scheme == "content")
        val resolver = c.contentResolver
        val result = JSObject()
        if (args.action == "export") {
            val record = JSONObject(checkNotNull(BaiduAuthStore(c).read()))
            if (!args.includeLogin) record.put("tokens", JSONObject.NULL).put("expires_at", 0)
            val payload = JSONObject().put("folder", args.folder).put("record", record)
            val data = encrypt(args.password, payload.toString().toByteArray())
            checkNotNull(resolver.openOutputStream(uri, "wt")).use { it.write(data) }
            result.put("folder", args.folder)
        } else {
            val bytes = ByteArrayOutputStream()
            checkNotNull(resolver.openInputStream(uri)).use { input ->
                val block = ByteArray(8192)
                while (true) {
                    val count = input.read(block)
                    if (count < 0) break
                    require(bytes.size() + count <= limit)
                    bytes.write(block, 0, count)
                }
            }
            val data = decrypt(args.password, bytes.toByteArray())
            val payload = JSONObject(data.toString(Charsets.UTF_8))
            result.put("folder", payload.getString("folder"))
            result.put("record", payload.getJSONObject("record").toString())
        }
        result.put("done", true)
        return result
    }
}
