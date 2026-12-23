package io.github.laughingparrot.fortinetautologin

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Passwords, encrypted with a key that never leaves Android Keystore. */
object Secrets {
    private const val KEY = "passwords"
    private const val CIPHER = "AES/GCM/NoPadding"
    private const val IV = 12

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(KEY, null) as SecretKey?)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(KEY, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply { init(spec) }.generateKey()
    }

    /** One file for each username and portal, named so that it shows neither. */
    private fun file(context: Context, name: String): File {
        val hash = MessageDigest.getInstance("SHA-256").digest(name.toByteArray())
        return File(File(context.filesDir, "passwords").apply { mkdirs() }, hash.joinToString("") { "%02x".format(it) })
    }

    fun save(context: Context, name: String, password: String) {
        val cipher = Cipher.getInstance(CIPHER).apply { init(Cipher.ENCRYPT_MODE, key()); updateAAD(name.toByteArray()) }
        val target = file(context, name)
        val part = File(target.path + ".part")
        part.writeBytes(cipher.iv + cipher.doFinal(password.toByteArray()))
        check(part.renameTo(target)) { "couldn't save the password" }
    }

    fun load(context: Context, name: String): String? {
        val data = file(context, name).takeIf { it.exists() }?.readBytes() ?: return null
        try {
            val cipher = Cipher.getInstance(CIPHER)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, data, 0, IV))
            cipher.updateAAD(name.toByteArray())
            return String(cipher.doFinal(data, IV, data.size - IV))
        } catch (e: Exception) {
            throw IllegalStateException("the saved password can't be read", e)
        }
    }

    fun delete(context: Context, name: String) {
        val file = file(context, name)
        check(!file.exists() || file.delete()) { "couldn't remove the password" }
    }
}
