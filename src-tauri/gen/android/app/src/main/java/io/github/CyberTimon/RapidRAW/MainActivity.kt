package io.github.CyberTimon.RapidRAW

import android.content.res.Configuration
import android.graphics.Color
import android.os.Bundle
import android.system.Os
import android.view.View
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.activity.OnBackPressedCallback
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

class MainActivity : TauriActivity() {
  private val safeMarginBackgroundColor = Color.rgb(24, 24, 24)
  private var webView: WebView? = null
  private var editorSystemBars: EditorSystemBarsArgs? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    // Must be set before QNN opens the DSP: the HTP skel library ships in the app's native lib folder.
    val nativeDir = applicationInfo.nativeLibraryDir
    try {
      Os.setenv("RAPIDRAW_NATIVE_LIB_DIR", nativeDir, true)
      Os.setenv(
        "ADSP_LIBRARY_PATH",
        "$nativeDir;/vendor/dsp/cdsp;/vendor/lib/rfsa/adsp;/system/lib/rfsa/adsp;/vendor/dsp",
        true
      )
    } catch (e: Exception) {
      android.util.Log.w("RapidRAW", "Could not set NPU library paths", e)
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

      insets
    }

    ViewCompat.requestApplyInsets(rootView)
    updateSystemBars(resources.configuration)
  }

  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    updateSystemBars(newConfig)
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
