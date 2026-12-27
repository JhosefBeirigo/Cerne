package org.cerne.library

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Armazenamento seguro de segredos (ex.: tokens OAuth Google Drive) usando
 * **Android Keystore** nativo (AES-256-GCM, chave não exportável em hardware).
 * Zero dependências externas (sem JetPack Security deprecado).
 */
object AndroidSecureStore {
  private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
  private const val PREFS_NAME = "cerne_secure_prefs"
  private const val PREF_TOKEN_KEY = "gdrive_oauth_blob"
  private const val GCM_TAG_BITS = 128
  private val ALLOWED_KEYS = setOf("gdrive", "webdav", "s3")

  private fun keyAliasFor(key: String): String = "cerne_key_${key}_v1"

  private fun prefKeyFor(key: String): String? {
    return when (key) {
      "gdrive" -> PREF_TOKEN_KEY
      "webdav" -> "webdav_cred_blob"
      "s3" -> "s3_cred_blob"
      else -> null
    }
  }

  @Synchronized
  private fun getOrCreateKey(key: String): SecretKey {
    val alias = keyAliasFor(key)
    val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
    val existing = ks.getKey(alias, null) as? SecretKey
    if (existing != null) return existing

    val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
    val spec = KeyGenParameterSpec.Builder(
      alias,
      KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
    )
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setKeySize(256)
      .build()
    gen.init(spec)
    return gen.generateKey()
  }

  @Synchronized
  private fun recreateKey(key: String): SecretKey {
    val alias = keyAliasFor(key)
    val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
    if (ks.containsAlias(alias)) {
      ks.deleteEntry(alias)
    }
    return getOrCreateKey(key)
  }

  fun saveSecret(context: Context, plaintext: String, key: String = "gdrive"): Boolean {
    if (key !in ALLOWED_KEYS) return false
    val prefKey = prefKeyFor(key) ?: return false
    return try {
      val encryptWith = { secretKey: SecretKey ->
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, secretKey)
        cipher.updateAAD(key.toByteArray(Charsets.UTF_8))
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8))
        val payload = ByteArray(1 + iv.size + ciphertext.size)
        payload[0] = iv.size.toByte()
        System.arraycopy(iv, 0, payload, 1, iv.size)
        System.arraycopy(ciphertext, 0, payload, 1 + iv.size, ciphertext.size)
        Base64.encodeToString(payload, Base64.NO_WRAP)
      }
      val encoded = try {
        encryptWith(getOrCreateKey(key))
      } catch (_: android.security.keystore.KeyPermanentlyInvalidatedException) {
        encryptWith(recreateKey(key))
      }
      context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        .edit()
        .putString(prefKey, encoded)
        .apply()
      true
    } catch (_: Exception) {
      false
    }
  }

  fun loadSecret(context: Context, key: String = "gdrive"): String? {
    val prefKey = prefKeyFor(key) ?: return null
    val encoded = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
      .getString(prefKey, null) ?: return null
    return try {
      val payload = Base64.decode(encoded, Base64.NO_WRAP)
      val minTagBytes = GCM_TAG_BITS / 8
      if (payload.size < 1 + 12 + minTagBytes) return null
      val ivLen = payload[0].toInt() and 0xff
      if (ivLen !in 12..16 || payload.size <= 1 + ivLen + minTagBytes) return null
      val iv = payload.copyOfRange(1, 1 + ivLen)
      val ciphertext = payload.copyOfRange(1 + ivLen, payload.size)
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(key), GCMParameterSpec(GCM_TAG_BITS, iv))
      cipher.updateAAD(key.toByteArray(Charsets.UTF_8))
      String(cipher.doFinal(ciphertext), Charsets.UTF_8)
    } catch (_: Exception) {
      null
    }
  }

  fun clearSecret(context: Context, key: String = "gdrive"): Boolean {
    val prefKey = prefKeyFor(key) ?: return false
    context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
      .edit()
      .remove(prefKey)
      .apply()
    return true
  }

  fun openExternalOAuthUrl(context: Context, url: String): Boolean {
    val uri = Uri.parse(url)
    if (
      uri.scheme?.equals("https", ignoreCase = true) != true ||
      uri.host?.equals("accounts.google.com", ignoreCase = true) != true ||
      uri.userInfo != null ||
      uri.path?.startsWith("/o/oauth2/") != true
    ) {
      return false
    }
    return try {
      val intent = Intent(Intent.ACTION_VIEW, uri).apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      context.startActivity(intent)
      true
    } catch (_: Exception) {
      false
    }
  }
}
