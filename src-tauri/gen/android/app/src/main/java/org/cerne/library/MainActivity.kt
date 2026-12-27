package org.cerne.library

import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

class MainActivity : TauriActivity() {
  private var immersiveReader = false
  private var lastCutoutDp = intArrayOf(0, 0, 0, 0)
  private val handler = Handler(Looper.getMainLooper())
  private var polling = false

  private val readerPollRunnable = object : Runnable {
    override fun run() {
      if (!polling) return
      val webView = findWebView(window.decorView)
      if (webView != null) {
        webView.evaluateJavascript("(function(){return Boolean(window.__cerneReaderActive);})()") { res ->
          val active = res == "true"
          if (active != immersiveReader) {
            immersiveReader = active
            applyBars()
            pushCutoutCssVars(webView, lastCutoutDp)
          }
        }
      }
      handler.postDelayed(this, 600L)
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
        // Dentro do livro: ZERO padding preto na raiz; o fundo do livro ocupa 100% da tela
        // e o CSS usa --cerne-cutout-* apenas para afastar o texto/header do furo da câmera.
        view.setPadding(0, 0, 0, 0)
      } else {
        // Na Biblioteca: barra de status visível, UI começa logo abaixo dela.
        val top = maxOf(cutout.top, status.top)
        view.setPadding(cutout.left, top, cutout.right, cutout.bottom)
      }
      pushCutoutCssVars(findWebView(window.decorView), cutoutDp)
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
      val webView = findWebView(window.decorView)
      if (webView != null) {
        if (event.action == KeyEvent.ACTION_DOWN) {
          val dir = if (code == KeyEvent.KEYCODE_VOLUME_UP) "up" else "down"
          val js =
            "(function(){if(window.__cerneReaderActive){if(typeof window.__cernePageFlip==='function'){window.__cernePageFlip('$dir');}else{window.dispatchEvent(new CustomEvent('cerne-volume-key',{detail:'$dir'}));}return true;}return false;})()"
          webView.evaluateJavascript(js) { res ->
            if (res != "true") {
              val am =
                getSystemService(android.content.Context.AUDIO_SERVICE) as android.media.AudioManager
              val adj = if (code == KeyEvent.KEYCODE_VOLUME_UP) {
                android.media.AudioManager.ADJUST_RAISE
              } else {
                android.media.AudioManager.ADJUST_LOWER
              }
              am.adjustStreamVolume(
                android.media.AudioManager.STREAM_MUSIC,
                adj,
                android.media.AudioManager.FLAG_SHOW_UI,
              )
            }
          }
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
  }

  override fun onResume() {
    super.onResume()
    if (!polling) {
      polling = true
      handler.post(readerPollRunnable)
    }
  }

  override fun onPause() {
    polling = false
    handler.removeCallbacks(readerPollRunnable)
    super.onPause()
  }

  override fun onWindowFocusChanged(hasFocus: Boolean) {
    super.onWindowFocusChanged(hasFocus)
    if (hasFocus) {
      applyBars()
    }
  }
}
