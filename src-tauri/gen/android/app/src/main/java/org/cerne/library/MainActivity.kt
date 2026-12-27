package org.cerne.library

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import org.json.JSONObject

class MainActivity : TauriActivity() {
  @Volatile
  private var immersiveReader = false
  private var lastCutoutDp = intArrayOf(0, 0, 0, 0)
  private var webViewRef: WebView? = null
  private var pendingOAuthJson: String? = null

  inner class CerneNativeBridge {
    @JavascriptInterface
    fun setReaderActive(active: Boolean) {
      runOnUiThread {
        if (immersiveReader != active) {
          immersiveReader = active
          applyBars()
          pushCutoutCssVars(webViewRef ?: findWebView(window.decorView), lastCutoutDp)
        }
      }
    }

    @JavascriptInterface
    fun saveSecret(key: String, plaintext: String): Boolean {
      return AndroidSecureStore.saveSecret(this@MainActivity, plaintext, key)
    }

    @JavascriptInterface
    fun loadSecret(key: String): String? {
      return AndroidSecureStore.loadSecret(this@MainActivity, key)
    }

    @JavascriptInterface
    fun clearSecret(key: String): Boolean {
      return AndroidSecureStore.clearSecret(this@MainActivity, key)
    }

    @JavascriptInterface
    fun openExternalOAuthUrl(url: String): Boolean {
      return AndroidSecureStore.openExternalOAuthUrl(this@MainActivity, url)
    }

    @JavascriptInterface
    fun consumePendingOAuthCallback(): String? {
      val value = pendingOAuthJson
      pendingOAuthJson = null
      return value
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webViewRef = webView
    webView.addJavascriptInterface(CerneNativeBridge(), "CerneAndroid")
  }

  private fun handleOAuthIntent(intent: Intent?) {
    val uri = intent?.data ?: return
    if (uri.scheme != "org.cerne.library" || uri.host != "oauth") return
    val payload = JSONObject().apply {
      put("code", uri.getQueryParameter("code") ?: JSONObject.NULL)
      put("state", uri.getQueryParameter("state") ?: JSONObject.NULL)
      put("error", uri.getQueryParameter("error") ?: JSONObject.NULL)
    }.toString()
    pendingOAuthJson = payload
    val wv = webViewRef ?: findWebView(window.decorView)
    if (wv != null) {
      val js =
        "(function(){window.dispatchEvent(new CustomEvent('cerne-oauth-callback',{detail:$payload}));})()"
      wv.post { wv.evaluateJavascript(js, null) }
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
      controller.show(WindowInsetsCompat.Type.statusBars())
      controller.hide(WindowInsetsCompat.Type.navigationBars())
    }
    findViewById<View>(android.R.id.content)?.let { ViewCompat.requestApplyInsets(it) }
  }

  private fun applyInsetsPadding() {
    val content = findViewById<View>(android.R.id.content) ?: return
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val cutout = insets.getInsets(WindowInsetsCompat.Type.displayCutout())
      val status = insets.getInsets(WindowInsetsCompat.Type.statusBars())
      val density = resources.displayMetrics.density.coerceAtLeast(1f)
      val cutoutDp = intArrayOf(
        kotlin.math.ceil(cutout.left / density).toInt(),
        kotlin.math.ceil(cutout.top / density).toInt(),
        kotlin.math.ceil(cutout.right / density).toInt(),
        kotlin.math.ceil(cutout.bottom / density).toInt(),
      )
      lastCutoutDp = cutoutDp

      if (immersiveReader) {
        view.setPadding(0, 0, 0, 0)
      } else {
        val top = maxOf(cutout.top, status.top)
        view.setPadding(cutout.left, top, cutout.right, cutout.bottom)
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
      if (immersiveReader) {
        val webView = webViewRef ?: findWebView(window.decorView)
        if (webView != null && event.action == KeyEvent.ACTION_DOWN) {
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
    applyInsetsPadding()
    applyBars()
    handleOAuthIntent(intent)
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
}
