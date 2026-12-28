package io.github.WeiSheiLindon.LotusRaw

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.Settings
import android.widget.Toast
import androidx.activity.result.ActivityResult
import androidx.annotation.RequiresApi
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

/**
 * Lets the user pick a folder to edit in place. The library works on file paths, so the picked
 * folder is turned into its path, which needs the "All files access" permission.
 */
@TauriPlugin
class FolderPickerPlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun pickFolder(invoke: Invoke) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
      invoke.reject("Opening a folder needs Android 11 or newer.")
    } else if (Environment.isExternalStorageManager()) {
      openPicker(invoke)
    } else {
      requestAccess(invoke)
    }
  }

  @RequiresApi(Build.VERSION_CODES.R)
  private fun requestAccess(invoke: Invoke) {
    val message = "Allow access to all files for LotusRaw, then go back"
    activity.runOnUiThread { Toast.makeText(activity, message, Toast.LENGTH_LONG).show() }
    val appPage = Intent(
      Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
      Uri.fromParts("package", activity.packageName, null)
    )
    try {
      startActivityForResult(invoke, appPage, "accessResult")
    } catch (e: ActivityNotFoundException) {
      val listPage = Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
      startActivityForResult(invoke, listPage, "accessResult")
    }
  }

  // The settings page always reports "cancelled", so check the permission itself.
  @RequiresApi(Build.VERSION_CODES.R)
  @ActivityCallback
  fun accessResult(invoke: Invoke, result: ActivityResult) {
    if (Environment.isExternalStorageManager()) {
      openPicker(invoke)
    } else {
      invoke.reject("LotusRaw needs access to all files to edit photos inside a folder.")
    }
  }

  private fun openPicker(invoke: Invoke) {
    startActivityForResult(invoke, Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), "folderResult")
  }

  @RequiresApi(Build.VERSION_CODES.R)
  @ActivityCallback
  fun folderResult(invoke: Invoke, result: ActivityResult) {
    val uri = result.data?.data
    if (result.resultCode != Activity.RESULT_OK || uri == null) {
      invoke.resolve(JSObject())
      return
    }
    val folder = folderOf(uri)
    if (folder == null || !folder.canRead()) {
      invoke.reject("Only folders in the phone's storage or on its SD card can be opened.")
      return
    }
    invoke.resolve(JSObject().put("path", folder.absolutePath))
  }

  /** The path behind a picked folder, or null if it isn't on a mounted storage volume. */
  @RequiresApi(Build.VERSION_CODES.R)
  private fun folderOf(uri: Uri): File? {
    if (uri.authority != "com.android.externalstorage.documents") return null
    val documentId = DocumentsContract.getTreeDocumentId(uri)
    val volumeId = documentId.substringBefore(':')
    val relativePath = documentId.substringAfter(':', "")
    val volumes = activity.getSystemService(StorageManager::class.java).storageVolumes
    val root = when (volumeId) {
      "primary" -> volumes.firstOrNull { it.isPrimary }?.directory
      "home" -> Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOCUMENTS)
      else -> volumes.firstOrNull { it.uuid.equals(volumeId, ignoreCase = true) }?.directory
    } ?: return null
    return (if (relativePath.isEmpty()) root else File(root, relativePath)).takeIf { it.isDirectory }
  }
}
