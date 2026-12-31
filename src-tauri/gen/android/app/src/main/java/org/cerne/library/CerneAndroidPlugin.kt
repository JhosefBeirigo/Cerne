package org.cerne.library

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.io.FileOutputStream

@InvokeArg
class SecretKeyArg {
  var key: String = "gdrive"
}

@InvokeArg
class SaveSecretArg {
  var key: String = "gdrive"
  var value: String = ""
}

@InvokeArg
class OpenOAuthArg {
  var url: String = ""
}

@InvokeArg
class WriteTreeFileArg {
  var relPath: String = ""
  var content: String = ""
}

@InvokeArg
class CopyToTreeArg {
  var srcPath: String = ""
  var relPath: String = ""
  var mimeType: String = "application/octet-stream"
}

@InvokeArg
class OpenExternalFileArg {
  var filePath: String = ""
  var mimeType: String = "application/octet-stream"
  var page: Int = 0
}

@InvokeArg
class PdfPageCountArg {
  var filePath: String = ""
}

@InvokeArg
class RenderPdfPageArg {
  var filePath: String = ""
  var page: Int = 1
  var dpi: Int = 130
}

/**
 * Plugin nativo Tauri v2 (Rust <-> Kotlin) — **não exposto ao JavaScript da WebView**.
 * Conecta o `kwallet.rs` e o `gdrive_sync.rs` ao `AndroidSecureStore` (AES-256-GCM no
 * `AndroidKeyStore`) e à abertura segura do navegador para OAuth.
 */
@TauriPlugin
class CerneAndroidPlugin(private val activity: Activity) : Plugin(activity) {

  private fun normalizeKey(raw: String): String {
    return when (raw) {
      "gdrive-oauth-tokens", "gdrive-oauth", "gdrive" -> "gdrive"
      "webdav-credentials", "webdav-sync", "webdav" -> "webdav"
      "s3-credentials", "s3-sync", "s3" -> "s3"
      else -> raw
    }
  }

  @Command
  fun storeSecret(invoke: Invoke) {
    val args = invoke.parseArgs(SaveSecretArg::class.java)
    val key = normalizeKey(args.key)
    val ok = AndroidSecureStore.saveSecret(activity, args.value, key)
    if (ok) {
      invoke.resolve(JSObject().apply { put("ok", true) })
    } else {
      invoke.reject("falha ao salvar segredo no Android Keystore")
    }
  }

  @Command
  fun loadSecret(invoke: Invoke) {
    val args = invoke.parseArgs(SecretKeyArg::class.java)
    val key = normalizeKey(args.key)
    val value = AndroidSecureStore.loadSecret(activity, key)
    val ret = JSObject()
    if (value != null) {
      ret.put("value", value)
    } else {
      ret.put("value", null)
    }
    invoke.resolve(ret)
  }

  @Command
  fun deleteSecret(invoke: Invoke) {
    val args = invoke.parseArgs(SecretKeyArg::class.java)
    val key = normalizeKey(args.key)
    val ok = AndroidSecureStore.clearSecret(activity, key)
    if (ok) {
      invoke.resolve(JSObject().apply { put("ok", true) })
    } else {
      invoke.reject("falha ao remover segredo do Android Keystore")
    }
  }

  @Command
  fun openOAuthUrl(invoke: Invoke) {
    val args = invoke.parseArgs(OpenOAuthArg::class.java)
    val ok = AndroidSecureStore.openExternalOAuthUrl(activity, args.url)
    if (ok) {
      invoke.resolve(JSObject().apply { put("ok", true) })
    } else {
      invoke.reject("não foi possível abrir o navegador para autenticação Google")
    }
  }

  private val syncthingPrefs by lazy {
    activity.getSharedPreferences("cerne_syncthing", Activity.MODE_PRIVATE)
  }

  @Command
  fun pickDirectory(invoke: Invoke) {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
      addFlags(
        Intent.FLAG_GRANT_READ_URI_PERMISSION or
          Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
          Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
      )
    }
    try {
      startActivityForResult(invoke, intent, "onPickDirectoryResult")
    } catch (e: Exception) {
      invoke.reject("não foi possível abrir o seletor de pastas do Android")
    }
  }

  @ActivityCallback
  private fun onPickDirectoryResult(invoke: Invoke, result: ActivityResult) {
    if (result.resultCode != Activity.RESULT_OK) {
      invoke.resolve(JSObject().apply { put("path", null) })
      return
    }
    val uri: Uri = result.data?.data ?: run {
      invoke.resolve(JSObject().apply { put("path", null) })
      return
    }
    try {
      val takeFlags =
        (result.data?.flags ?: 0) and
          (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
      if (takeFlags != 0) {
        activity.contentResolver.takePersistableUriPermission(uri, takeFlags)
      }
    } catch (_: Exception) {
      // Alguns provedores não oferecem permissão persistente; segue com a temporária.
    }

    val directPath = treeUriToFilesystemPath(uri)
    val friendlyPath = directPath ?: uri.lastPathSegment ?: "Pasta Syncthing"
    syncthingPrefs.edit()
      .putString("tree_uri", uri.toString())
      .putString("display_path", friendlyPath)
      .apply()

    // Android 11+ (Scoped Storage): `File.canRead()` pode retornar true no diretório mesmo
    // quando arquivos criados por outro app (ex.: Syncthing) retornam EACCES para o Rust.
    // Por isso verificamos leitura real do manifesto; se falhar, espelhamos via ContentResolver
    // (SAF oficial, sem exigir MANAGE_EXTERNAL_STORAGE) para o cacheDir do app.
    val canDirectlyReadManifest = if (directPath != null) {
      try {
        val m = File(directPath, "cerne-sync.json")
        if (m.isFile) {
          m.inputStream().use { it.read() >= 0 }
        } else {
          false
        }
      } catch (_: Exception) {
        false
      }
    } else {
      false
    }
    if (canDirectlyReadManifest && directPath != null) {
      invoke.resolve(JSObject().apply {
        put("path", directPath)
        put("displayPath", friendlyPath)
      })
      return
    }

    Thread {
      try {
        val stagedDir = File(activity.cacheDir, "syncthing_bundle")
        stagedDir.mkdirs()
        copyTreeToDir(uri, DocumentsContract.getTreeDocumentId(uri), stagedDir)
        invoke.resolve(JSObject().apply {
          put("path", stagedDir.absolutePath)
          put("displayPath", friendlyPath)
        })
      } catch (e: Exception) {
        invoke.reject("não foi possível ler a pasta selecionada no Android: ${e.message}")
      }
    }.start()
  }

  @Command
  fun refreshPickedTree(invoke: Invoke) {
    val rawUri = syncthingPrefs.getString("tree_uri", null)
    if (rawUri.isNullOrBlank()) {
      invoke.resolve(JSObject().apply { put("path", null) })
      return
    }
    val uri = Uri.parse(rawUri)
    Thread {
      try {
        val stagedDir = File(activity.cacheDir, "syncthing_bundle")
        stagedDir.mkdirs()
        copyTreeToDir(uri, DocumentsContract.getTreeDocumentId(uri), stagedDir, onlyProgressJson = false)
        invoke.resolve(JSObject().apply {
          put("path", stagedDir.absolutePath)
          put("displayPath", syncthingPrefs.getString("display_path", null))
        })
      } catch (e: Exception) {
        invoke.reject("falha ao atualizar espelho da pasta Syncthing: ${e.message}")
      }
    }.start()
  }

  @Command
  fun refreshPickedProgress(invoke: Invoke) {
    val rawUri = syncthingPrefs.getString("tree_uri", null)
    if (rawUri.isNullOrBlank()) {
      invoke.resolve(JSObject().apply { put("path", null) })
      return
    }
    val uri = Uri.parse(rawUri)
    Thread {
      try {
        val stagedDir = File(activity.cacheDir, "syncthing_bundle")
        stagedDir.mkdirs()
        copyTreeToDir(uri, DocumentsContract.getTreeDocumentId(uri), stagedDir, onlyProgressJson = true)
        invoke.resolve(JSObject().apply {
          put("path", stagedDir.absolutePath)
          put("displayPath", syncthingPrefs.getString("display_path", null))
        })
      } catch (e: Exception) {
        invoke.reject("falha ao atualizar progresso Syncthing: ${e.message}")
      }
    }.start()
  }

  @Command
  fun writeFileToPickedTree(invoke: Invoke) {
    val args = invoke.parseArgs(WriteTreeFileArg::class.java)
    val relPath = args.relPath.trim().trimStart('/')
    if (relPath.isEmpty() || relPath.contains("..") || relPath.contains('\\')) {
      invoke.reject("caminho relativo inválido")
      return
    }
    val rawUri = syncthingPrefs.getString("tree_uri", null)
    if (rawUri.isNullOrBlank()) {
      invoke.reject("nenhuma pasta Syncthing selecionada no Android")
      return
    }
    val uri = Uri.parse(rawUri)
    val segments = relPath.split('/').filter { it.isNotEmpty() }
    if (segments.isEmpty()) {
      invoke.reject("caminho relativo vazio")
      return
    }
    Thread {
      try {
        val resolver = activity.contentResolver
        var parentDocId = DocumentsContract.getTreeDocumentId(uri)
        for (i in 0 until segments.size - 1) {
          val dirName = segments[i]
          val existingDirId = findChildDocumentId(uri, parentDocId, dirName)
          parentDocId = if (existingDirId != null) {
            existingDirId
          } else {
            val parentUri = DocumentsContract.buildDocumentUriUsingTree(uri, parentDocId)
            val created = DocumentsContract.createDocument(
              resolver,
              parentUri,
              DocumentsContract.Document.MIME_TYPE_DIR,
              dirName
            ) ?: throw IllegalStateException("não foi possível criar subpasta $dirName")
            DocumentsContract.getDocumentId(created)
          }
        }
        val fileName = segments.last()
        val existingFileId = findChildDocumentId(uri, parentDocId, fileName)
        val fileUri = if (existingFileId != null) {
          DocumentsContract.buildDocumentUriUsingTree(uri, existingFileId)
        } else {
          val parentUri = DocumentsContract.buildDocumentUriUsingTree(uri, parentDocId)
          DocumentsContract.createDocument(
            resolver,
            parentUri,
            "application/json",
            fileName
          ) ?: throw IllegalStateException("não foi possível criar arquivo $fileName")
        }
        val bytes = args.content.toByteArray(Charsets.UTF_8)
        resolver.openOutputStream(fileUri, "wt")?.use { out ->
          out.write(bytes)
          out.flush()
        } ?: throw IllegalStateException("não foi possível abrir escrita em $fileName")

        // Mantém espelho local em cacheDir sincronizado.
        val stagedFile = File(File(activity.cacheDir, "syncthing_bundle"), relPath)
        stagedFile.parentFile?.mkdirs()
        stagedFile.writeBytes(bytes)

        invoke.resolve(JSObject().apply { put("ok", true) })
      } catch (e: Exception) {
        invoke.reject("falha ao gravar na pasta Syncthing Android: ${e.message}")
      }
    }.start()
  }

  @Command
  fun copyFileToPickedTree(invoke: Invoke) {
    val args = invoke.parseArgs(CopyToTreeArg::class.java)
    val relPath = args.relPath.trim().trimStart('/')
    val srcPath = args.srcPath.trim()
    if (relPath.isEmpty() || relPath.contains("..") || relPath.contains('\\') || srcPath.isEmpty()) {
      invoke.reject("caminho inválido para cópia na pasta Syncthing")
      return
    }
    val rawUri = syncthingPrefs.getString("tree_uri", null)
    if (rawUri.isNullOrBlank()) {
      invoke.reject("nenhuma pasta Syncthing selecionada no Android")
      return
    }
    val srcFile = File(srcPath)
    if (!srcFile.isFile) {
      invoke.reject("arquivo de origem não encontrado")
      return
    }
    val uri = Uri.parse(rawUri)
    val segments = relPath.split('/').filter { it.isNotEmpty() }
    if (segments.isEmpty()) {
      invoke.reject("caminho relativo vazio")
      return
    }
    val mime = args.mimeType.ifBlank { "application/octet-stream" }
    Thread {
      try {
        val resolver = activity.contentResolver
        var parentDocId = DocumentsContract.getTreeDocumentId(uri)
        for (i in 0 until segments.size - 1) {
          val dirName = segments[i]
          val existingDirId = findChildDocumentId(uri, parentDocId, dirName)
          parentDocId = if (existingDirId != null) {
            existingDirId
          } else {
            val parentUri = DocumentsContract.buildDocumentUriUsingTree(uri, parentDocId)
            val created = DocumentsContract.createDocument(
              resolver,
              parentUri,
              DocumentsContract.Document.MIME_TYPE_DIR,
              dirName
            ) ?: throw IllegalStateException("não foi possível criar subpasta $dirName")
            DocumentsContract.getDocumentId(created)
          }
        }
        val fileName = segments.last()
        val existingFileId = findChildDocumentId(uri, parentDocId, fileName)
        val fileUri = if (existingFileId != null) {
          DocumentsContract.buildDocumentUriUsingTree(uri, existingFileId)
        } else {
          val parentUri = DocumentsContract.buildDocumentUriUsingTree(uri, parentDocId)
          DocumentsContract.createDocument(
            resolver,
            parentUri,
            mime,
            fileName
          ) ?: throw IllegalStateException("não foi possível criar arquivo $fileName")
        }
        resolver.openOutputStream(fileUri, "wt")?.use { out ->
          srcFile.inputStream().use { input ->
            input.copyTo(out)
          }
          out.flush()
        } ?: throw IllegalStateException("não foi possível gravar $fileName")

        invoke.resolve(JSObject().apply { put("ok", true) })
      } catch (e: Exception) {
        invoke.reject("falha ao copiar arquivo para Syncthing Android: ${e.message}")
      }
    }.start()
  }

  @Command
  fun openExternalFile(invoke: Invoke) {
    val args = invoke.parseArgs(OpenExternalFileArg::class.java)
    val srcFile = File(args.filePath)
    if (!srcFile.isFile) {
      invoke.reject("arquivo não encontrado para abrir externamente")
      return
    }
    try {
      val extDir = File(activity.cacheDir, "external_open")
      extDir.mkdirs()
      val target = File(extDir, srcFile.name)
      if (srcFile.absolutePath != target.absolutePath) {
        srcFile.copyTo(target, overwrite = true)
      }
      // Copia sidecar .sdr se existir (compatível com KOReader)
      val srcSdr = File(srcFile.parentFile, "${srcFile.nameWithoutExtension}.sdr")
      if (srcSdr.isDirectory) {
        val dstSdr = File(extDir, srcSdr.name)
        dstSdr.mkdirs()
        srcSdr.listFiles()?.forEach { f ->
          if (f.isFile) f.copyTo(File(dstSdr, f.name), overwrite = true)
        }
      }
      val authority = "${activity.packageName}.fileprovider"
      val uri = androidx.core.content.FileProvider.getUriForFile(activity, authority, target)
      val intent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, args.mimeType.ifBlank { "*/*" })
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        if (args.page > 0) {
          putExtra("page", args.page)
          putExtra("PageNumber", args.page)
          putExtra("com.adobe.reader.page", args.page)
        }
      }
      val chooser = Intent.createChooser(intent, "Abrir com visualizador externo").apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      activity.startActivity(chooser)
      invoke.resolve(JSObject().apply { put("ok", true) })
    } catch (e: Exception) {
      invoke.reject("não foi possível abrir o arquivo em outro aplicativo: ${e.message}")
    }
  }

  private val pdfRenderLock = Any()
  private var cachedPdfPath: String? = null
  private var cachedPfd: android.os.ParcelFileDescriptor? = null
  private var cachedRenderer: android.graphics.pdf.PdfRenderer? = null

  private fun closePdfRendererLocked() {
    try { cachedRenderer?.close() } catch (_: Exception) {}
    try { cachedPfd?.close() } catch (_: Exception) {}
    cachedRenderer = null
    cachedPfd = null
    cachedPdfPath = null
  }

  private fun getOrOpenPdfRendererLocked(file: File): android.graphics.pdf.PdfRenderer {
    val abs = file.absolutePath
    val existing = cachedRenderer
    if (existing != null && cachedPdfPath == abs) {
      return existing
    }
    closePdfRendererLocked()

    val pfd = android.os.ParcelFileDescriptor.open(file, android.os.ParcelFileDescriptor.MODE_READ_ONLY)
    val renderer = try {
      android.graphics.pdf.PdfRenderer(pfd)
    } catch (e: Exception) {
      try { pfd.close() } catch (_: Exception) {}
      throw e
    }
    cachedPfd = pfd
    cachedRenderer = renderer
    cachedPdfPath = abs
    return renderer
  }

  @Suppress("DEPRECATION")
  override fun onDestroy() {
    synchronized(pdfRenderLock) {
      closePdfRendererLocked()
    }
    super.onDestroy()
  }

  @Command
  fun pdfPageCount(invoke: Invoke) {
    val args = invoke.parseArgs(PdfPageCountArg::class.java)
    val file = File(args.filePath)
    if (!file.isFile) {
      invoke.resolve(JSObject().apply { put("count", 0) })
      return
    }
    Thread {
      synchronized(pdfRenderLock) {
        try {
          val renderer = getOrOpenPdfRendererLocked(file)
          invoke.resolve(JSObject().apply { put("count", renderer.pageCount) })
        } catch (_: Exception) {
          closePdfRendererLocked()
          invoke.resolve(JSObject().apply { put("count", 0) })
        }
      }
    }.start()
  }

  @Command
  fun renderPdfPage(invoke: Invoke) {
    val args = invoke.parseArgs(RenderPdfPageArg::class.java)
    val file = File(args.filePath)
    if (!file.isFile) {
      invoke.reject("PDF não encontrado")
      return
    }
    val targetPageIdx = (args.page - 1).coerceAtLeast(0)
    val safeDpi = args.dpi.coerceIn(72, 160)
    Thread {
      synchronized(pdfRenderLock) {
        try {
          val renderer = getOrOpenPdfRendererLocked(file)
          if (renderer.pageCount <= 0) {
            invoke.reject("PDF sem páginas")
            return@Thread
          }
          val idx = targetPageIdx.coerceIn(0, renderer.pageCount - 1)
          renderer.openPage(idx).use { page ->
            val scale = safeDpi / 72f
            val maxDim = 1600
            var width = (page.width * scale).toInt().coerceAtLeast(1)
            var height = (page.height * scale).toInt().coerceAtLeast(1)
            if (width > maxDim || height > maxDim) {
              val shrink = minOf(maxDim.toFloat() / width, maxDim.toFloat() / height)
              width = (width * shrink).toInt().coerceAtLeast(1)
              height = (height * shrink).toInt().coerceAtLeast(1)
            }
            val bitmap = android.graphics.Bitmap.createBitmap(
              width,
              height,
              android.graphics.Bitmap.Config.ARGB_8888
            )
            try {
              bitmap.eraseColor(android.graphics.Color.WHITE)
              page.render(bitmap, null, null, android.graphics.pdf.PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
              // Nome único evita race condition entre escrita no Kotlin e leitura/remoção no Rust.
              val outFile = File(activity.cacheDir, "cerne_pdf_page_${idx}_${safeDpi}_${System.nanoTime()}.jpg")
              FileOutputStream(outFile).use { fos ->
                bitmap.compress(android.graphics.Bitmap.CompressFormat.JPEG, 82, fos)
              }
              invoke.resolve(JSObject().apply { put("path", outFile.absolutePath) })
            } finally {
              bitmap.recycle()
            }
          }
        } catch (e: Exception) {
          closePdfRendererLocked()
          invoke.reject("falha ao renderizar página do PDF no Android: ${e.message}")
        }
      }
    }.start()
  }

  private fun findChildDocumentId(treeUri: Uri, parentDocId: String, targetName: String): String? {
    val resolver = activity.contentResolver
    val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
    val projection = arrayOf(
      DocumentsContract.Document.COLUMN_DOCUMENT_ID,
      DocumentsContract.Document.COLUMN_DISPLAY_NAME
    )
    resolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
      val idIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
      val nameIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
      while (cursor.moveToNext()) {
        val name = cursor.getString(nameIdx) ?: continue
        if (name == targetName) {
          return cursor.getString(idIdx)
        }
      }
    }
    return null
  }

  private fun treeUriToFilesystemPath(treeUri: Uri): String? {
    return try {
      val docId = DocumentsContract.getTreeDocumentId(treeUri) ?: return null
      val parts = docId.split(":", limit = 2)
      if (parts.isEmpty()) return null
      val type = parts[0]
      val rel = if (parts.size > 1) parts[1].trimStart('/') else ""
      if (type.equals("primary", ignoreCase = true)) {
        val base = Environment.getExternalStorageDirectory().absolutePath
        if (rel.isEmpty()) base else "$base/$rel"
      } else {
        if (rel.isEmpty()) "/storage/$type" else "/storage/$type/$rel"
      }
    } catch (_: Exception) {
      null
    }
  }

  private fun copyTreeToDir(
    treeUri: Uri,
    parentDocId: String,
    targetDir: File,
    onlyProgressJson: Boolean = false
  ) {
    val resolver = activity.contentResolver
    val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
    val projection = arrayOf(
      DocumentsContract.Document.COLUMN_DOCUMENT_ID,
      DocumentsContract.Document.COLUMN_DISPLAY_NAME,
      DocumentsContract.Document.COLUMN_MIME_TYPE,
      DocumentsContract.Document.COLUMN_SIZE,
      DocumentsContract.Document.COLUMN_LAST_MODIFIED
    )
    resolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
      val idIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
      val nameIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
      val mimeIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
      val sizeIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_SIZE)
      val mtimeIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
      while (cursor.moveToNext()) {
        val childId = cursor.getString(idIdx) ?: continue
        val rawName = cursor.getString(nameIdx) ?: continue
        if (rawName.contains('/') || rawName.contains('\\') || rawName == "." || rawName == "..") {
          continue
        }
        val mime = cursor.getString(mimeIdx) ?: ""
        val size = if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) cursor.getLong(sizeIdx) else -1L
        val lastModified = if (mtimeIdx >= 0 && !cursor.isNull(mtimeIdx)) cursor.getLong(mtimeIdx) else 0L
        val dst = File(targetDir, rawName)
        if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
          val allowed = if (onlyProgressJson) {
            rawName == "progress"
          } else {
            rawName == "files" || rawName == "covers" || rawName == "progress" || rawName == "vault" || rawName == "vault_blobs"
          }
          if (allowed) {
            dst.mkdirs()
            copyTreeToDir(treeUri, childId, dst, onlyProgressJson)
          }
          continue
        }
        val isJson = rawName.endsWith(".json", ignoreCase = true)
        val isMutableState = isJson || rawName.equals("vault_state.enc", ignoreCase = true)
        if (onlyProgressJson && !isJson) {
          continue
        }
        // JSONs e vault_state.enc podem mudar de conteúdo mantendo o mesmo tamanho em bytes;
        // sempre atualiza esses arquivos, pulando apenas binários imutáveis com mesmo tamanho.
        if (!isMutableState && size >= 0 && dst.isFile && dst.length() == size) {
          continue
        }
        val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, childId)
        val tmp = File(targetDir, "$rawName.cerne_tmp")
        try {
          resolver.openInputStream(docUri)?.use { input ->
            FileOutputStream(tmp).use { output ->
              input.copyTo(output)
            }
          }
          if (tmp.isFile) {
            if (dst.exists()) dst.delete()
            if (tmp.renameTo(dst) && lastModified > 0L) {
              dst.setLastModified(lastModified)
            }
          }
        } catch (_: Exception) {
          if (tmp.exists()) tmp.delete()
        }
      }
    }
  }
}
