package io.github.WeiSheiLindon.LotusRaw

import android.content.res.Configuration
import android.graphics.Color
import android.os.Bundle
import android.os.Process
import android.system.Os
import android.view.View
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.activity.OnBackPressedCallback
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.File

class MainActivity : TauriActivity() {
  private val safeMarginBackgroundColor = Color.rgb(24, 24, 24)
  private var webView: WebView? = null
  private var editorSystemBars: EditorSystemBarsArgs? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    // Must be set before QNN opens the DSP, which loads one of the downloaded libraries (npu_libraries.rs).
    val npuDir = File(noBackupFilesDir, "npu").path
    try {
      Os.setenv("RAPIDRAW_NPU_DIR", npuDir, true)
      Os.setenv(
        "ADSP_LIBRARY_PATH",
        "$npuDir;/vendor/dsp/cdsp;/vendor/lib/rfsa/adsp;/system/lib/rfsa/adsp;/vendor/dsp",
        true
      )
    } catch (e: Exception) {
      android.util.Log.w("LotusRaw", "Could not set NPU library paths", e)
    }
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)

    val rootView: View = findViewById(android.R.id.content)
    rootView.setBackgroundColor(safeMarginBackgroundColor)

    ViewCompat.setOnApplyWindowInsetsListener(rootView) { view, insets ->
      val systemBars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      val bottomPadding = if (insets.isVisible(WindowInsetsCompat.Type.ime())) {
        ime.bottom
      } else {
        systemBars.bottom
      }

      view.setPadding(
        systemBars.left,
        systemBars.top,
        systemBars.right,
        bottomPadding
      )

      // The padding has made room for the keyboard. The WebView would subtract it again for a frame.
      WindowInsetsCompat.Builder(insets).setInsets(WindowInsetsCompat.Type.ime(), Insets.NONE).build()
    }

    ViewCompat.requestApplyInsets(rootView)
    updateSystemBars(resources.configuration)
  }

  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    updateSystemBars(newConfig)
  }

  // Closing the app ends its process, so no decoding, AI or export goes on. The Rust side does that once it has
  // saved everything; this is for when it is stuck. If the app was opened again meanwhile, Android restarts it in a new
  // process (`stateNotNeeded` in the manifest).
  override fun onDestroy() {
    super.onDestroy()
    if (!isFinishing) return
    Thread {
      Thread.sleep(2000)
      Process.killProcess(Process.myPid())
    }.start()
  }

  /** The bars to hide while a photo is being edited, or null outside the editor. */
  fun setEditorSystemBars(bars: EditorSystemBarsArgs?) {
    editorSystemBars = bars
    updateSystemBars(resources.configuration)
  }

  // Hidden bars still appear for a moment after a swipe from the screen edge.
  private fun updateSystemBars(configuration: Configuration) {
    val controller = WindowInsetsControllerCompat(window, window.decorView)
    controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    // Outside the editor, a phone on its side has no height to spare for the status bar.
    val isPhoneLandscape =
      configuration.orientation == Configuration.ORIENTATION_LANDSCAPE && configuration.smallestScreenWidthDp < 600
    val hideStatusBar = editorSystemBars?.hideStatusBar ?: isPhoneLandscape
    val hideNavigationBar = editorSystemBars?.hideNavigationBar ?: false
    setBarHidden(controller, WindowInsetsCompat.Type.statusBars(), hideStatusBar)
    setBarHidden(controller, WindowInsetsCompat.Type.navigationBars(), hideNavigationBar)
  }

  private fun setBarHidden(controller: WindowInsetsControllerCompat, bar: Int, hidden: Boolean) {
    if (hidden) controller.hide(bar) else controller.show(bar)
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    this.webView = webView

    webView.setBackgroundColor(safeMarginBackgroundColor)
    webView.fitsSystemWindows = true
    webView.settings.useWideViewPort = true

    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        this@MainActivity.webView?.evaluateJavascript("window.__handleAndroidBack()", null)
      }
    })
  }
}
