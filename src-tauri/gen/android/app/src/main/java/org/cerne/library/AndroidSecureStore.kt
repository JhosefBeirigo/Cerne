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
  private const val KEY_ALIAS = "cerne_gdrive_oauth_key_v1"
  private const val PREFS_NAME = "cerne_secure_prefs"
  private const val PREF_TOKEN_KEY = "gdrive_oauth_blob"
  private const val GCM_TAG_BITS = 128

  @Synchronized
  private fun getOrCreateKey(): SecretKey {
    val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
    val existing = ks.getKey(KEY_ALIAS, null) as? SecretKey
    if (existing != null) return existing

    val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
    val spec = KeyGenParameterSpec.Builder(
      KEY_ALIAS,
      KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
    )
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setKeySize(256)
      .build()
    gen.init(spec)
    return gen.generateKey()
  }

  fun saveSecret(context: Context, plaintext: String): Boolean {
    val cipher = Cipher.getInstance("AES/GCM/NoPadding")
    cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
    val iv = cipher.iv
    val ciphertext = cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8))
    val payload = ByteArray(1 + iv.size + ciphertext.size)
    payload[0] = iv.size.toByte()
    System.arraycopy(iv, 0, payload, 1, iv.size)
    System.arraycopy(ciphertext, 0, payload, 1 + iv.size, ciphertext.size)
    val encoded = Base64.encodeToString(payload, Base64.NO_WRAP)
    return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
      .edit()
      .putString(PREF_TOKEN_KEY, encoded)
      .commit()
  }

  fun loadSecret(context: Context): String? {
    val encoded = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
      .getString(PREF_TOKEN_KEY, null) ?: return null
    return try {
      val payload = Base64.decode(encoded, Base64.NO_WRAP)
      val minTagBytes = GCM_TAG_BITS / 8
      if (payload.size < 1 + 12 + minTagBytes) return null
      val ivLen = payload[0].toInt() and 0xff
      if (ivLen !in 12..16 || payload.size <= 1 + ivLen + minTagBytes) return null
      val iv = payload.copyOfRange(1, 1 + ivLen)
      val ciphertext = payload.copyOfRange(1 + ivLen, payload.size)
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(GCM_TAG_BITS, iv))
      String(cipher.doFinal(ciphertext), Charsets.UTF_8)
    } catch (_: Exception) {
      null
    }
  }

  fun clearSecret(context: Context): Boolean {
    return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
      .edit()
      .remove(PREF_TOKEN_KEY)
      .commit()
  }

  fun openExternalOAuthUrl(context: Context, url: String): Boolean {
    val uri = Uri.parse(url)
    if (
      uri.scheme != "https" ||
      uri.host != "accounts.google.com" ||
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
