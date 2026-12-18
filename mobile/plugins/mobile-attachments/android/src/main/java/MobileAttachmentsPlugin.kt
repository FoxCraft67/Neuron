package dev.neuron.mobileattachments

import android.app.Activity
import android.net.Uri
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import android.webkit.WebView
import androidx.core.view.ContentInfoCompat
import androidx.core.view.ViewCompat
import app.tauri.Logger
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.UUID

@InvokeArg
class CopyUriArgs {
  lateinit var uri: String
  lateinit var destPath: String
  var maxBytes: Long = 50L * 1024L * 1024L
}

private class FileTooLargeException(val displayName: String) : IOException("File too large: $displayName")

private data class UriMeta(val name: String?, val mime: String?, val size: Long?)

private data class OpenedMedia(val stream: InputStream, val name: String, val mime: String)

/**
 * Android attachment bridge for Neuron:
 * - Copies `content://` URIs picked via the system file/photo picker into Neuron's attachments folder.
 * - Registers [ViewCompat.setOnReceiveContentListener] on the WebView (paired with `RustWebView.onCreateInputConnection`
 *   via `WRY_RUSTWEBVIEW_CLASS_EXTENSION`) so Samsung Keyboard, Gboard and other IMEs allow pasting clipboard images
 *   directly into the composer.
 */
@TauriPlugin
class MobileAttachmentsPlugin(private val activity: Activity) : Plugin(activity) {

  companion object {
    private const val PASTED_DIR = "pasted-media"
    private const val STALE_MS = 5L * 60L * 1000L
    // Safety cap on staged clipboard pastes (Rust enforces the exact remote-transfer limit with localized errors).
    private const val MAX_STAGED_BYTES = 50L * 1024L * 1024L
    private const val COPY_BUFFER_SIZE = 64 * 1024
    private val SUPPORTED_MIME_TYPES = arrayOf(
      "image/*",
      "image/png",
      "image/jpeg",
      "image/webp",
      "image/gif",
    )
  }

  override fun load(webView: WebView) {
    super.load(webView)
    webView.post {
      ViewCompat.setOnReceiveContentListener(webView, SUPPORTED_MIME_TYPES) { _, payload ->
        val split = payload.partition { item ->
          item.uri?.scheme == "content"
        }
        val uriContent = split.first ?: return@setOnReceiveContentListener payload
        handleReceivedUris(webView, uriContent)
        split.second
      }
    }
  }

  /** Streams a `content://` URI to [CopyUriArgs.destPath], enforcing [CopyUriArgs.maxBytes]. */
  @Command
  fun copyUri(invoke: Invoke) {
    val args = invoke.parseArgs(CopyUriArgs::class.java)
    Thread {
      val destFile = File(args.destPath)
      try {
        val uri = Uri.parse(args.uri)
        if (uri.scheme != "content") {
          throw SecurityException("Only content:// URIs are allowed")
        }
        val meta = queryMeta(uri)
        val mime = resolveMime(uri, meta.mime, meta.name)
        val name = resolvePickedName(uri, meta.name, mime)
        if (meta.size != null && meta.size > args.maxBytes) {
          throw FileTooLargeException(name)
        }
        val input = activity.contentResolver.openInputStream(uri)
          ?: throw IOException("Cannot open URI: ${args.uri}")
        val written = input.use { stream ->
          copyBounded(stream, destFile, args.maxBytes, name)
        }
        val ret = JSObject()
        ret.put("name", name)
        ret.put("mime", mime)
        ret.put("size", written)
        invoke.resolve(ret)
      } catch (e: FileTooLargeException) {
        destFile.delete()
        invoke.reject("TOO_LARGE:${e.displayName}")
      } catch (e: Exception) {
        destFile.delete()
        Logger.error("mobile-attachments: copyUri failed: $e")
        invoke.reject(e.message ?: e.toString())
      }
    }.start()
  }

  private fun handleReceivedUris(webView: WebView, content: ContentInfoCompat) {
    val clip = content.clip
    val clipMime = (0 until clip.description.mimeTypeCount)
      .asSequence()
      .map { clip.description.getMimeType(it) }
      .firstOrNull { it.startsWith("image/") }

    // Open every InputStream synchronously while the IME's temporary URI read permission is guaranteed active.
    val opened = mutableListOf<OpenedMedia>()
    try {
      for (i in 0 until clip.itemCount) {
        val uri = clip.getItemAt(i).uri ?: continue
        val meta = queryMeta(uri)
        val mime = resolveMime(uri, meta.mime ?: clipMime, meta.name).ifEmpty { "image/png" }
        val name = resolvePastedName(meta.name, mime)
        val stream = try {
          activity.contentResolver.openInputStream(uri)
        } catch (e: Exception) {
          Logger.error("mobile-attachments: failed to open pasted URI: $e")
          null
        } ?: continue
        opened.add(OpenedMedia(stream, name, mime))
      }
    } catch (e: Exception) {
      opened.forEach { runCatching { it.stream.close() } }
      Logger.error("mobile-attachments: failed to prepare pasted media: $e")
      return
    }
    if (opened.isEmpty()) return

    Thread {
      pruneStalePastedFiles()
      val stagedPaths = mutableListOf<String>()
      for (item in opened) {
        val dir = File(File(activity.cacheDir, PASTED_DIR), UUID.randomUUID().toString())
        val dest = File(dir, item.name)
        try {
          item.stream.use { input ->
            copyBounded(input, dest, MAX_STAGED_BYTES, item.name)
          }
          stagedPaths.add(dest.absolutePath)
        } catch (e: Exception) {
          dir.deleteRecursively()
          Logger.error("mobile-attachments: failed to stage pasted media: $e")
        }
      }
      if (stagedPaths.isEmpty()) return@Thread
      val jsonPaths = JSONArray(stagedPaths).toString()
      val script = """
        (function(paths) {
          var target = document.activeElement && document.activeElement.closest
            ? document.activeElement.closest('[data-paste-attachments]')
            : null;
          if (!target && !document.querySelector('[role="dialog"]')) {
            var all = document.querySelectorAll('[data-paste-attachments]');
            for (var i = 0; i < all.length; i++) {
              if (all[i].getClientRects().length > 0) { target = all[i]; break; }
            }
          }
          if (target) {
            target.dispatchEvent(new CustomEvent('neuron:paste-attachments', {
              detail: { kind: 'files', paths: paths }
            }));
          }
        })($jsonPaths);
      """.trimIndent()
      webView.post { webView.evaluateJavascript(script, null) }
    }.start()
  }

  private fun queryMeta(uri: Uri): UriMeta {
    val mime = try {
      activity.contentResolver.getType(uri)
    } catch (_: Exception) {
      null
    }
    var name: String? = null
    var size: Long? = null
    try {
      activity.contentResolver.query(
        uri,
        arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
        null,
        null,
        null,
      )?.use { cursor ->
        if (cursor.moveToFirst()) {
          val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
          if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
            name = cursor.getString(nameIdx)
          }
          val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
          if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
            val s = cursor.getLong(sizeIdx)
            if (s >= 0) size = s
          }
        }
      }
    } catch (_: Exception) {
      // Some clipboard / third-party content providers do not implement OpenableColumns queries.
    }
    return UriMeta(name, mime, size)
  }

  private fun resolveMime(uri: Uri, rawMime: String?, displayName: String?): String {
    val cleaned = rawMime?.trim()?.lowercase(Locale.US)
    if (!cleaned.isNullOrEmpty() && cleaned != "application/octet-stream") {
      return if (cleaned == "image/jpg") "image/jpeg" else cleaned
    }
    val candidate = displayName ?: uri.lastPathSegment ?: ""
    val ext = candidate.substringAfterLast('.', "").lowercase(Locale.US)
    if (ext.isNotEmpty()) {
      MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)?.let { return it }
    }
    return cleaned ?: ""
  }

  private fun resolvePickedName(uri: Uri, displayName: String?, mime: String): String {
    val raw = displayName?.takeIf { it.isNotBlank() }
      ?: uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
      ?: "file"
    return ensureExtension(sanitizeFilename(raw), mime)
  }

  private fun resolvePastedName(displayName: String?, mime: String): String {
    val ext = extensionForMime(mime) ?: "png"
    val raw = displayName?.trim()?.takeIf { it.isNotEmpty() }
    val generic = raw == null ||
      raw.equals("image", ignoreCase = true) ||
      raw.equals("image.png", ignoreCase = true) ||
      raw.equals("image.jpg", ignoreCase = true) ||
      raw.equals("image.jpeg", ignoreCase = true) ||
      raw.all { it.isDigit() }
    if (generic) {
      val stamp = SimpleDateFormat("HH-mm-ss", Locale.US).format(Date())
      return "pasted-image-$stamp.$ext"
    }
    return ensureExtension(sanitizeFilename(raw!!), mime)
  }

  private fun sanitizeFilename(name: String): String {
    val leaf = name.substringAfterLast('/').substringAfterLast('\\')
    val cleaned = leaf.map { ch ->
      if (ch.code < 32 || "<>:\"/\\|?*".indexOf(ch) >= 0) '_' else ch
    }.joinToString("").trim().trim('.')
    return if (cleaned.isEmpty()) "file" else cleaned.take(120)
  }

  private fun ensureExtension(name: String, mime: String): String {
    val dot = name.lastIndexOf('.')
    if (dot > 0 && dot < name.length - 1) return name
    val ext = extensionForMime(mime) ?: return name
    return "$name.$ext"
  }

  private fun extensionForMime(mime: String): String? {
    return when (mime.lowercase(Locale.US)) {
      "image/png" -> "png"
      "image/jpeg", "image/jpg" -> "jpg"
      "image/gif" -> "gif"
      "image/webp" -> "webp"
      "image/bmp" -> "bmp"
      "image/svg+xml" -> "svg"
      "image/avif" -> "avif"
      "image/heic" -> "heic"
      "image/heif" -> "heif"
      "application/pdf" -> "pdf"
      else -> MimeTypeMap.getSingleton().getExtensionFromMimeType(mime)
    }
  }

  private fun copyBounded(input: InputStream, dest: File, maxBytes: Long, displayName: String): Long {
    dest.parentFile?.mkdirs()
    var total = 0L
    val buf = ByteArray(COPY_BUFFER_SIZE)
    FileOutputStream(dest).use { out ->
      while (true) {
        val n = input.read(buf)
        if (n == -1) break
        if (n == 0) continue
        total += n
        if (total > maxBytes) {
          throw FileTooLargeException(displayName)
        }
        out.write(buf, 0, n)
      }
      out.flush()
    }
    return total
  }

  private fun pruneStalePastedFiles() {
    val root = File(activity.cacheDir, PASTED_DIR)
    val children = root.listFiles() ?: return
    val cutoff = System.currentTimeMillis() - STALE_MS
    for (child in children) {
      if (child.lastModified() < cutoff) {
        child.deleteRecursively()
      }
    }
  }
}
