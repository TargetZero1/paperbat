package dev.paperbat.pdf

import android.app.Activity
import android.net.Uri
import android.provider.OpenableColumns
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.io.File
import java.io.IOException
import java.util.UUID

@InvokeArg
class ImportFileArgs {
    lateinit var uri: String
}

@TauriPlugin
class PaperbatFileImportPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun importFile(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(ImportFileArgs::class.java)
            val uri = Uri.parse(args.uri)
            if (uri.scheme != "content") {
                invoke.reject("Unsupported Android document URI")
                return
            }

            val displayName = activity.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME),
                null,
                null,
                null
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (index >= 0) cursor.getString(index) else null
                } else {
                    null
                }
            }

            val originalName = (displayName ?: uri.lastPathSegment ?: "imported-file")
                .substringAfterLast('/')
                .substringAfterLast('\\')
            val safeName = originalName.replace(Regex("[^A-Za-z0-9._-]"), "_")
                .ifBlank { "imported-file" }

            val importDirectory = File(activity.cacheDir, "paperbat-imports")
            if (!importDirectory.exists() && !importDirectory.mkdirs()) {
                throw IOException("Could not create the private import directory")
            }

            val destination = File(importDirectory, "${UUID.randomUUID()}-$safeName")
            val input = activity.contentResolver.openInputStream(uri)
                ?: throw IOException("Android could not open the selected document")
            input.use { source ->
                destination.outputStream().use { output ->
                    source.copyTo(output)
                }
            }

            if (!destination.isFile || destination.length() == 0L) {
                destination.delete()
                throw IOException("The selected document is empty or unreadable")
            }

            invoke.resolveObject(destination.absolutePath)
        } catch (error: Exception) {
            invoke.reject(error.message ?: "Could not import the selected Android document")
        }
    }
}
