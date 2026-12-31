package org.cerne.library

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.Settings
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.util.concurrent.atomic.AtomicReference
import org.json.JSONObject

class MainActivity : TauriActivity() {
  @Volatile
  private var immersiveReader = false
  @Volatile
  private var volumePagingEnabled = false
  private var lastCutoutDp = intArrayOf(0, 0, 0, 0)
  @Volatile
  private var webViewReady = false
  private var webViewRef: WebView? = null
  private val pendingOAuth = AtomicReference<String?>(null)
  private var storagePermissionPrompted = false

  private fun ensureStoragePermission() {
    if (storagePermissionPrompted) return
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      if (!Environment.isExternalStorageManager()) {
        storagePermissionPrompted = true
        try {
          val intent = Intent(
            Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
            Uri.parse("package:$packageName")
          )
          startActivity(intent)
        } catch (_: Exception) {
          try {
            startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
          } catch (_: Exception) {
            // Sem tela de configuração disponível
          }
        }
      }
    } else {
      val needsRead = ContextCompat.checkSelfPermission(
        this,
        Manifest.permission.READ_EXTERNAL_STORAGE
      ) != PackageManager.PERMISSION_GRANTED
      val needsWrite = Build.VERSION.SDK_INT <= Build.VERSION_CODES.Q &&
        ContextCompat.checkSelfPermission(
          this,
          Manifest.permission.WRITE_EXTERNAL_STORAGE
        ) != PackageManager.PERMISSION_GRANTED
      if (needsRead || needsWrite) {
        storagePermissionPrompted = true
        val perms = if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.Q) {
          arrayOf(
            Manifest.permission.READ_EXTERNAL_STORAGE,
            Manifest.permission.WRITE_EXTERNAL_STORAGE
          )
        } else {
          arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
        }
        ActivityCompat.requestPermissions(this, perms, 1001)
      }
    }
  }

  /**
   * Ponte JavaScript mínima e sem segredos: expõe **apenas** controle visual de tela cheia
   * para evitar qualquer exposição de tokens/credenciais a scripts executados na WebView.
   * O acesso a `AndroidSecureStore` fica reservado a código nativo Kotlin/Rust.
   */
  inner class CerneNativeBridge {
    @JavascriptInterface
    fun setReaderActive(active: Boolean) {
      runOnUiThread {
        if (immersiveReader != active) {
          immersiveReader = active
          applyBars()
          pushCutoutCssVars(webViewRef ?: findWebView(window.decorView), lastCutoutDp)
        }
        if (!active) {
          volumePagingEnabled = false
        }
      }
    }

    @JavascriptInterface
    fun setVolumePagingEnabled(enabled: Boolean) {
      volumePagingEnabled = enabled
    }

    @JavascriptInterface
    fun notifyWebViewReady() {
      webViewReady = true
      runOnUiThread {
        val wv = webViewRef ?: findWebView(window.decorView)
        if (wv != null) {
          pendingOAuth.getAndSet(null)?.let { dispatchOAuthToWebView(wv, it) }
        }
      }
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webViewReady = false
    webViewRef = webView
    // Impede que o zoom de fonte do sistema Android desalinhe a camada de texto dos PDFs.
    webView.settings.textZoom = 100
    webView.addJavascriptInterface(CerneNativeBridge(), "CerneAndroid")
  }

  private fun dispatchOAuthToWebView(webView: WebView, payloadJson: String) {
    val js =
      "(function(){window.dispatchEvent(new CustomEvent('cerne-oauth-callback',{detail:$payloadJson}));})()"
    webView.post { webView.evaluateJavascript(js, null) }
  }

  private fun handleOAuthIntent(intent: Intent?) {
    val uri = intent?.data ?: return
    val schemeOk = uri.scheme?.equals("org.cerne.library", ignoreCase = true) == true
    val hostOk = uri.host?.equals("oauth", ignoreCase = true) == true
    if (!schemeOk || !hostOk) return
    val payload = JSONObject().apply {
      put("code", uri.getQueryParameter("code") ?: JSONObject.NULL)
      put("state", uri.getQueryParameter("state") ?: JSONObject.NULL)
      put("error", uri.getQueryParameter("error") ?: JSONObject.NULL)
    }.toString()
    // Evita replay do mesmo code/state caso a Activity seja recriada.
    intent.data = null
    val wv = webViewRef ?: findWebView(window.decorView)
    if (wv != null && webViewReady) {
      dispatchOAuthToWebView(wv, payload)
    } else {
      pendingOAuth.set(payload)
    }
  }

  private fun pushCutoutCssVars(webView: WebView?, d: IntArray) {
    if (webView == null) return
    val l = if (immersiveReader) d[0] else 0
    val t = if (immersiveReader) d[1] else 0
    val r = if (immersiveReader) d[2] else 0
    val b = if (immersiveReader) d[3] else 0
    webView.evaluateJavascript(
      "(function(){var s=document.documentElement.style;" +
        "s.setProperty('--cerne-cutout-left','${l}px');" +
        "s.setProperty('--cerne-cutout-top','${t}px');" +
        "s.setProperty('--cerne-cutout-right','${r}px');" +
        "s.setProperty('--cerne-cutout-bottom','${b}px');})()",
      null,
    )
  }

  private fun applyBars() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      window.attributes = window.attributes.apply {
        layoutInDisplayCutoutMode =
          WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
      }
    } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
      window.attributes = window.attributes.apply {
        layoutInDisplayCutoutMode =
          WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
      }
    }
    val controller = WindowCompat.getInsetsController(window, window.decorView)
    controller.systemBarsBehavior =
      WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    if (immersiveReader) {
      controller.hide(WindowInsetsCompat.Type.systemBars())
    } else {
      controller.show(WindowInsetsCompat.Type.systemBars())
    }
    findViewById<View>(android.R.id.content)?.let { ViewCompat.requestApplyInsets(it) }
  }

  private fun applyInsetsPadding() {
    val content = findViewById<View>(android.R.id.content) ?: return
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val cutout = insets.getInsets(WindowInsetsCompat.Type.displayCutout())
      val status = insets.getInsets(WindowInsetsCompat.Type.statusBars())
      val nav = insets.getInsets(WindowInsetsCompat.Type.navigationBars())
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      val density = resources.displayMetrics.density.coerceAtLeast(1f)
      val cutoutDp = intArrayOf(
        kotlin.math.ceil(cutout.left / density).toInt(),
        kotlin.math.ceil(cutout.top / density).toInt(),
        kotlin.math.ceil(cutout.right / density).toInt(),
        kotlin.math.ceil(cutout.bottom / density).toInt(),
      )
      lastCutoutDp = cutoutDp

      if (immersiveReader) {
        // Respeita o teclado virtual (ime) ao editar notas ou usar "Ir para".
        view.setPadding(0, 0, 0, ime.bottom)
      } else {
        val left = maxOf(cutout.left, nav.left)
        val top = maxOf(cutout.top, status.top)
        val right = maxOf(cutout.right, nav.right)
        val bottom = maxOf(cutout.bottom, nav.bottom, ime.bottom)
        view.setPadding(left, top, right, bottom)
      }
      pushCutoutCssVars(webViewRef ?: findWebView(window.decorView), cutoutDp)
      insets
    }
    ViewCompat.requestApplyInsets(content)
  }

  private fun findWebView(root: View?): WebView? {
    if (root == null) return null
    if (root is WebView) return root
    if (root is ViewGroup) {
      for (i in 0 until root.childCount) {
        val found = findWebView(root.getChildAt(i))
        if (found != null) return found
      }
    }
    return null
  }

  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    val code = event.keyCode
    if (code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN) {
      if (immersiveReader && volumePagingEnabled) {
        val webView = webViewRef ?: findWebView(window.decorView)
        if (webView != null && event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
          val dir = if (code == KeyEvent.KEYCODE_VOLUME_UP) "up" else "down"
          val js =
            "(function(){if(typeof window.__cernePageFlip==='function'){window.__cernePageFlip('$dir');}else{window.dispatchEvent(new CustomEvent('cerne-volume-key',{detail:'$dir'}));}})()"
          webView.evaluateJavascript(js, null)
        }
        return true
      }
    }
    return super.dispatchKeyEvent(event)
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    applyInsetsPadding()
    applyBars()
    handleOAuthIntent(intent)
    ensureStoragePermission()
  }

  override fun onResume() {
    super.onResume()
    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    handleOAuthIntent(intent)
  }

  override fun onWindowFocusChanged(hasFocus: Boolean) {
    super.onWindowFocusChanged(hasFocus)
    if (hasFocus) {
      applyBars()
    }
  }

  override fun onDestroy() {
    webViewRef = null
    super.onDestroy()
  }
}
