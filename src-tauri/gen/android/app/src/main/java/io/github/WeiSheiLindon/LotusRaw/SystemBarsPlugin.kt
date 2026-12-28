package io.github.WeiSheiLindon.LotusRaw

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class EditorSystemBarsArgs {
  var editing: Boolean = false
  var hideStatusBar: Boolean = false
  var hideNavigationBar: Boolean = false
}

/** Tells the activity which system bars to hide while a photo is being edited. */
@TauriPlugin
class SystemBarsPlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun setEditorSystemBars(invoke: Invoke) {
    val args = invoke.parseArgs(EditorSystemBarsArgs::class.java)
    activity.runOnUiThread {
      (activity as MainActivity).setEditorSystemBars(args.takeIf { it.editing })
      invoke.resolve()
    }
  }
}
