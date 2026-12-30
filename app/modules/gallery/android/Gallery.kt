package exact.local.gallery

import android.app.Activity
import android.content.ContentValues
import android.content.Context
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.view.HapticFeedbackConstants
import exact.android.ExactModule
import exact.android.ExactModuleContext
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlin.coroutines.suspendCoroutine

fun exactModule(context: ExactModuleContext): ExactModule = object : ExactModule(context) {}

private fun <T> resumeOnMain(continuation: kotlin.coroutines.Continuation<T>, result: Result<T>) {
    Handler(Looper.getMainLooper()).post {
        result.fold({ continuation.resume(it) }, { continuation.resumeWithException(it) })
    }
}

/** Runs `work` on its own thread and returns to the main one with its result. */
private suspend fun <T> offMain(work: () -> T): T = suspendCoroutine { waiting ->
    thread { resumeOnMain(waiting, runCatching(work)) }
}

/** A circle's name as a folder name. */
private fun folder(album: String): String {
    val safe = album.map { if (it in "/\\:*?\"<>|" || it.isISOControl()) ' ' else it }.joinToString("").trim('.', ' ')
    return safe.take(60).ifEmpty { "Kuddu Chat" }
}

/** Copies one photo into Pictures/<album>. A photo saved there before is left as it is. */
private fun save(context: Context, url: String, album: String) {
    val name = "kuddu-" + url.substringAfterLast('/') + ".jpg"
    val path = Environment.DIRECTORY_PICTURES + "/" + folder(album) + "/"
    val images = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
    val resolver = context.contentResolver
    val there = resolver.query(
        images,
        arrayOf(MediaStore.Images.Media._ID),
        "${MediaStore.Images.Media.DISPLAY_NAME}=? AND ${MediaStore.Images.Media.RELATIVE_PATH}=?",
        arrayOf(name, path),
        null,
    )?.use { it.count > 0 } ?: false
    if (there) return

    val connection = URL(url).openConnection() as HttpURLConnection
    connection.connectTimeout = 15_000
    connection.readTimeout = 30_000
    try {
        check(connection.responseCode == 200) { "server answered ${connection.responseCode}" }
        val entry = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, name)
            put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg")
            put(MediaStore.Images.Media.RELATIVE_PATH, path)
            // Hidden from the gallery until the whole file is written.
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val made = checkNotNull(resolver.insert(images, entry)) { "the gallery refused the photo" }
        try {
            checkNotNull(resolver.openOutputStream(made)).use { out ->
                connection.inputStream.use { it.copyTo(out) }
            }
            resolver.update(made, ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }, null, null)
        } catch (failure: Throwable) {
            resolver.delete(made, null, null)
            throw failure
        }
    } finally {
        connection.disconnect()
    }
}

/** Saves each URL, one per line, and reports after each. `job` tells one request from the next. */
suspend fun saves(
    context: ExactModuleContext,
    job: String,
    urls: String,
    album: String,
    emit: suspend (Saving) -> Unit,
): Saving {
    suspendCoroutine { ready -> resumeOnMain(ready, Result.success(Unit)) }
    val wanted = urls.split('\n').filter { it.isNotEmpty() }
    val total = wanted.size.toDouble()
    var done = 0
    var failed = 0
    var open = true
    context.onStop { open = false }
    emit(Saving(0.0, 0.0, total, wanted.isNotEmpty()))
    // Without an app context there is no gallery to write to.
    val app = context.androidContext
    for (url in wanted) {
        if (!open) break
        val saved = offMain { runCatching { save(checkNotNull(app), url, album) }.isSuccess }
        if (saved) done += 1 else failed += 1
        if (open && done + failed < wanted.size) emit(Saving(done.toDouble(), failed.toDouble(), total, true))
    }
    val last = Saving(done.toDouble(), failed.toDouble(), total, false)
    (context.androidContext as? Activity)?.window?.decorView?.performHapticFeedback(
        if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.LONG_PRESS,
    )
    if (open) emit(last)
    return last
}
