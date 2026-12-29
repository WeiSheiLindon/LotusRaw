package io.github.WeiSheiLindon.LotusRaw

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.database.Cursor
import android.net.Uri
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.MediaStore
import android.provider.Settings
import android.widget.Toast
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import kotlin.concurrent.thread
import org.json.JSONObject

@InvokeArg
class MediaChangesArgs {
  lateinit var mediaName: String
  lateinit var homes: Array<String>
  var version: String? = null
  var generation: Long = 0
}

/** What the "format" column says for a folder. The number comes from MTP. */
private const val FOLDER_FORMAT = 12289

/**
 * What the app's folder browser needs from Android: the "All files access" permission, the storage
 * volumes, and what Android's media index knows about the folders on them.
 */
@TauriPlugin
class StoragePlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun requestAccess(invoke: Invoke) {
    if (Environment.isExternalStorageManager()) {
      invoke.resolve()
      return
    }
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
  @ActivityCallback
  fun accessResult(invoke: Invoke, result: ActivityResult) {
    if (Environment.isExternalStorageManager()) {
      invoke.resolve()
    } else {
      invoke.reject("LotusRaw needs access to all files to edit photos inside a folder.")
    }
  }

  @Command
  fun volumes(invoke: Invoke) {
    val volumes = JSArray()
    for (volume in activity.getSystemService(StorageManager::class.java).storageVolumes) {
      val path = volume.directory?.absolutePath ?: continue
      volumes.put(
        JSObject()
          .put("path", path)
          .put("label", volume.getDescription(activity))
          .put("isPrimary", volume.isPrimary)
          .put("mediaName", volume.mediaStoreVolumeName)
      )
    }
    invoke.resolve(JSObject().put("volumes", volumes))
  }

  private class IndexedFolder(var modified: Long = 0) {
    val extensions = HashMap<String, Int>()
  }

  /**
   * What Android's media index knows about the folders in `homes`. Without the `version` of an
   * earlier call, or after Android rebuilt its index, that is `index`: all folders, with their
   * modification time and the number of files per extension. Otherwise it is `changed`: the folders
   * that are new or have changes since `generation`. Changes made while a memory card was in a PC or camera are in
   * there too, even when they left the folder's own date alone.
   *
   * Reading this is much faster than listing the folders. An app's file access goes through
   * MediaProvider, which looks up every single file while it lists a folder.
   */
  @Command
  fun mediaChanges(invoke: Invoke) {
    val args = invoke.parseArgs(MediaChangesArgs::class.java)
    thread {
      try {
        val version = MediaStore.getVersion(activity, args.mediaName)
        val generation = MediaStore.getGeneration(activity, args.mediaName)
        val result = JSObject().put("version", version).put("generation", generation)
        if (version != args.version) {
          result.put("index", readIndex(args))
        } else if (generation != args.generation && args.homes.isNotEmpty()) {
          result.put("changed", readChanged(args))
        }
        invoke.resolve(result)
      } catch (e: Exception) {
        invoke.reject(e.toString())
      }
    }
  }

  private fun readIndex(args: MediaChangesArgs): JSArray {
    val folders = HashMap<String, IndexedFolder>()
    query(args, arrayOf(MediaStore.MediaColumns.DATA, "format", MediaStore.MediaColumns.DATE_MODIFIED)) { row ->
      val path = row.getString(0)
      val slash = path.lastIndexOf('/')
      if (row.getInt(1) == FOLDER_FORMAT) {
        folders.getOrPut(path, ::IndexedFolder).modified = row.getLong(2)
      } else if (path[slash + 1] != '.') {
        val extension = path.substring(slash + 1).substringAfterLast('.', "").lowercase()
        folders.getOrPut(path.substring(0, slash), ::IndexedFolder).extensions.merge(extension, 1, Int::plus)
      }
    }
    val index = JSArray()
    for ((path, folder) in folders) {
      index.put(
        JSObject()
          .put("path", path)
          .put("modified", folder.modified)
          .put("extensions", JSONObject(folder.extensions as Map<*, *>))
      )
    }
    return index
  }

  private fun readChanged(args: MediaChangesArgs): JSArray {
    val folders = HashSet<String>()
    query(args, arrayOf(MediaStore.MediaColumns.DATA, "format"), args.generation) { row ->
      val path = row.getString(0)
      File(path).parent?.let(folders::add)
      if (row.getInt(1) == FOLDER_FORMAT) folders.add(path)
    }
    return JSArray(folders)
  }

  private fun query(
    args: MediaChangesArgs,
    columns: Array<String>,
    since: Long = -1,
    onRow: (Cursor) -> Unit
  ) {
    if (args.homes.isEmpty()) return
    val path = MediaStore.MediaColumns.DATA
    // '0' is the character after '/', so this finds the folder itself and everything in it.
    val inHome = args.homes.joinToString(" OR ") { "$path = ? OR ($path > ? AND $path < ?)" }
    val values = args.homes.flatMap { listOf(it, "$it/", "${it}0") } + since.toString()
    activity.contentResolver.query(
      MediaStore.Files.getContentUri(args.mediaName),
      columns,
      "($inHome) AND ${MediaStore.MediaColumns.GENERATION_MODIFIED} > CAST(? AS INTEGER)",
      values.toTypedArray(),
      null
    )?.use { rows ->
      while (rows.moveToNext()) if (!rows.isNull(0)) onRow(rows)
    }
  }
}
