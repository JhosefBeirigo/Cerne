package org.cerne.library

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class SecretKeyArg {
  var key: String = "gdrive"
}

@InvokeArg
class SaveSecretArg {
  var key: String = "gdrive"
  var value: String = ""
}

@InvokeArg
class OpenOAuthArg {
  var url: String = ""
}

/**
 * Plugin nativo Tauri v2 (Rust <-> Kotlin) — **não exposto ao JavaScript da WebView**.
 * Conecta o `kwallet.rs` e o `gdrive_sync.rs` ao `AndroidSecureStore` (AES-256-GCM no
 * `AndroidKeyStore`) e à abertura segura do navegador para OAuth.
 */
@TauriPlugin
class CerneAndroidPlugin(private val activity: Activity) : Plugin(activity) {

  private fun normalizeKey(raw: String): String {
    return when (raw) {
      "gdrive-oauth-tokens", "gdrive-oauth", "gdrive" -> "gdrive"
      "webdav-credentials", "webdav-sync", "webdav" -> "webdav"
      "s3-credentials", "s3-sync", "s3" -> "s3"
      else -> raw
    }
  }

  @Command
  fun storeSecret(invoke: Invoke) {
    val args = invoke.parseArgs(SaveSecretArg::class.java)
    val key = normalizeKey(args.key)
    val ok = AndroidSecureStore.saveSecret(activity, args.value, key)
    if (ok) {
      invoke.resolve(JSObject().apply { put("ok", true) })
    } else {
      invoke.reject("falha ao salvar segredo no Android Keystore")
    }
  }

  @Command
  fun loadSecret(invoke: Invoke) {
    val args = invoke.parseArgs(SecretKeyArg::class.java)
    val key = normalizeKey(args.key)
    val value = AndroidSecureStore.loadSecret(activity, key)
    val ret = JSObject()
    if (value != null) {
      ret.put("value", value)
    } else {
      ret.put("value", null)
    }
    invoke.resolve(ret)
  }

  @Command
  fun deleteSecret(invoke: Invoke) {
    val args = invoke.parseArgs(SecretKeyArg::class.java)
    val key = normalizeKey(args.key)
    val ok = AndroidSecureStore.clearSecret(activity, key)
    if (ok) {
      invoke.resolve(JSObject().apply { put("ok", true) })
    } else {
      invoke.reject("falha ao remover segredo do Android Keystore")
    }
  }

  @Command
  fun openOAuthUrl(invoke: Invoke) {
    val args = invoke.parseArgs(OpenOAuthArg::class.java)
    val ok = AndroidSecureStore.openExternalOAuthUrl(activity, args.url)
    if (ok) {
      invoke.resolve(JSObject().apply { put("ok", true) })
    } else {
      invoke.reject("não foi possível abrir o navegador para autenticação Google")
    }
  }
}
