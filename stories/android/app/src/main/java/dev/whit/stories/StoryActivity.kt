package dev.whit.stories

import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Rect
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.LocaleList
import android.os.Looper
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.util.Log
import android.view.Gravity
import android.view.InputDevice
import android.view.MotionEvent
import android.view.PixelCopy
import android.view.View
import android.view.ViewTreeObserver
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.platform.ComposeView
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import stories.stories
import java.io.File
import java.io.FileOutputStream
import java.io.PrintWriter
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.IntBuffer
import java.util.Locale
import java.util.TimeZone
import java.util.UUID
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.zip.Deflater
import kotlin.concurrent.thread

private val W get() = stageWidth * SCALE
private val H get() = stageHeight * SCALE
private fun ms() = SystemClock.elapsedRealtimeNanos() / 1e6

// A boot-time configuration change can replace the Activity even after the
// bridge has received a frame. Keep the authenticated socket with the task.
internal class StorySession : ViewModel() {
    val endpoint = "whit_" + UUID.randomUUID()
    private val server = LocalServerSocket(endpoint)
    // A channel can hand a line to a view and lose it, if that view is
    // cancelled before it runs again. So the channel only says that lines have
    // arrived, and they wait here for whichever view comes next. The bound
    // pauses the reader until then.
    private val lines = ArrayBlockingQueue<String>(16)
    private val arrived = Channel<Unit>(Channel.CONFLATED)
    private val connected = CompletableDeferred<LocalSocket?>()
    @Volatile private var connection: LocalSocket? = null
    @Volatile private var closed = false
    private var started = false
    var testRecreated = false
    var testRecreatedDuringDrag = false
    data class Contact(val x: Float, val y: Float, val id: Int)
    var contact: Contact? = null
    var padState = PositionPadState()
    val story = mutableStateOf(PAD)
    val generation = mutableIntStateOf(0)

    fun start(token: String, log: File) {
        if (started) return
        started = true
        log.writeText("")
        thread(name = "whit-contacts") {
            try {
                val socket = server.accept()
                connection = socket
                if (closed) {
                    socket.close()
                    return@thread
                }
                val input = socket.inputStream.bufferedReader()
                if (input.readLine() != token || closed) return@thread
                Log.i("WhitStory", "Bridge connected")
                connected.complete(socket)
                while (!closed) {
                    val line = input.readLine() ?: break
                    while (!closed && !lines.offer(line, 100, TimeUnit.MILLISECONDS)) Unit
                    arrived.trySend(Unit)
                }
            } catch (e: Exception) {
                if (!closed) Log.e("WhitStory", "Input stream failed", e)
            } finally {
                connected.complete(null)
                arrived.close()
                connection?.close()
            }
        }
    }

    suspend fun socket() = connected.await()

    /** Handle every line in order, until the stream ends. */
    suspend fun receive(handle: (String) -> Unit) {
        do {
            while (true) handle(lines.poll() ?: break)
        } while (arrived.receiveCatching().isSuccess)
    }

    override fun onCleared() {
        closed = true
        arrived.cancel()
        connection?.close()
        // Closing a file descriptor alone can leave accept() blocked on Linux.
        runCatching { Os.shutdown(server.fileDescriptor, OsConstants.SHUT_RDWR) }
        server.close()
    }
}

// This is a dedicated fixture. It can only see its own window and has no
// Internet, input injection or screen capture permission.
class StoryActivity : ComponentActivity() {
    private lateinit var pad: ComposeView
    private lateinit var session: StorySession
    private lateinit var trace: PrintWriter
    private val main = Handler(Looper.getMainLooper())
    private val writer = HandlerThread("whit-crop").apply { start() }
    private val worker = Handler(writer.looper)
    private lateinit var encoder: Encoder
    private var image: Bitmap? = null
    private var captureLayer: ((Int, Double) -> Unit)? = null
    private var useLayer = false
    private val layerDrawn = Runnable { requestCrop() }
    private var previous: Bitmap? = null
    private val generation get() = session.generation
    @Volatile private var client: LocalSocket? = null
    @Volatile private var closed = false
    private var serial = 0
    private var down: Long? = null
    private var restoring = false
    private var dispatched = 0.0
    private var copying = false
    private var pending = false
    private var attempts = 0
    private val retry = Runnable { requestCrop() }
    private val draw = ViewTreeObserver.OnPreDrawListener {
        // The renderer collects these callbacks before it calls onDraw.
        if (client != null) {
            if (!useLayer) {
                pad.viewTreeObserver.registerFrameCommitCallback { requestCrop() }
            } else if (session.story.value != PAD) {
                // A child with its own graphics layer can redraw without
                // running the modifier that records the stage.
                main.removeCallbacks(layerDrawn)
                main.post(layerDrawn)
            }
        }
        true
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setShowWhenLocked(true)
        setTurnScreenOn(true)
        // The size of the stage, which the launcher checks in every frame.
        stageWidth = intent.getIntExtra("stageWidth", stageWidth)
        stageHeight = intent.getIntExtra("stageHeight", stageHeight)
        // The launcher sets these on every runtime, so that both platforms
        // show the same text and dates. Compose reads the configuration of
        // these resources.
        intent.getStringExtra("timezone")?.let { TimeZone.setDefault(TimeZone.getTimeZone(it)) }
        intent.getStringExtra("locale")?.let { tag ->
            val locale = Locale.forLanguageTag(tag)
            Locale.setDefault(locale)
            val config = Configuration(resources.configuration).apply { setLocales(LocaleList(locale)) }
            @Suppress("DEPRECATION")
            resources.updateConfiguration(config, resources.displayMetrics)
        }
        val token = requireNotNull(intent.getStringExtra("session"))
        require(token.matches(Regex("[0-9a-f]{32}")))
        session = ViewModelProvider(this)[StorySession::class.java]
        val log = File(filesDir, "contacts.csv")
        session.start(token, log)
        useLayer = intent.getStringExtra("capture") == "layer"
        encoder = Encoder(intent.getBooleanExtra("portableColors", false))
        trace = PrintWriter(FileOutputStream(log, true))
        val surround = FrameLayout(this).apply { setBackgroundColor(Color.MAGENTA) }
        pad = ComposeView(this).apply {
            setContent {
                val capture = if (useLayer) {
                    // The same recorded commands feed the real Android window
                    // and the snapshot. Do not wait for the window to commit.
                    val layer = rememberGraphicsLayer()
                    val scope = rememberCoroutineScope()
                    Modifier.drawWithContent {
                        layer.record { this@drawWithContent.drawContent() }
                        drawLayer(layer)
                        captureLayer = { id, start ->
                            scope.launch {
                                try {
                                    val bitmap = layer.toImageBitmap().asAndroidBitmap()
                                    worker.post { readLayer(bitmap, id, start) }
                                } catch (e: Exception) {
                                    if (!closed) {
                                        Log.e("WhitStory", "Layer snapshot failed", e)
                                        finish()
                                    }
                                }
                            }
                        }
                        if (client != null) {
                            main.removeCallbacks(layerDrawn)
                            main.post(layerDrawn)
                        }
                    }
                } else Modifier
                key(generation.intValue) {
                    val story = stories.find { it.id == session.story.value }
                    if (story != null) StoryStage(capture, story)
                    else PositionPad(capture, session.padState) { phase, x, y ->
                        // Correlate the old view's cancel with the new view's
                        // down using the original contact ID and coordinates.
                        val event = if (restoring && phase == 'B') 'R' else phase
                        trace.println("$serial,$event,$x,$y,${ms()},${generation.intValue}")
                        trace.flush()
                    }
                }
            }
        }
        File(filesDir, "stories.json").writeText(manifest())
        val warmup = ComposeView(this).apply { setContent { Box(Modifier.fillMaxSize().clickable {}) } }
        surround.addView(warmup, FrameLayout.LayoutParams(1, 1))
        surround.addView(pad, FrameLayout.LayoutParams(W, H, Gravity.CENTER))
        setContentView(surround)
        pad.viewTreeObserver.addOnPreDrawListener(draw)
        // A posted runnable can run while boot-time insets and keyguard
        // still obscure the Activity. Wait for a real foreground frame.
        val ready = object : ViewTreeObserver.OnPreDrawListener {
            override fun onPreDraw(): Boolean {
                if (!pad.hasWindowFocus() || pad.width != W || pad.height != H) return true
                pad.viewTreeObserver.removeOnPreDrawListener(this)
                pad.viewTreeObserver.registerFrameCommitCallback {
                    main.postDelayed({
                        if (!closed) {
                            // The launcher times the warm-up from these files.
                            File(filesDir, "warmup").writeText("")
                            touch(warmup)
                            File(filesDir, "warmed").writeText("")
                            surround.removeView(warmup)
                            publishBounds(session.endpoint)
                        }
                    }, 500)
                }
                return true
            }
        }
        pad.viewTreeObserver.addOnPreDrawListener(ready)
    }

    // The first touch of a process makes ART verify much of Compose. On a busy
    // Mac that has taken so long that apksim ended the app as unresponsive. Do
    // it before anyone waits, on a view that nobody sees.
    private fun touch(view: View) {
        val time = SystemClock.uptimeMillis()
        for (action in intArrayOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
            val event = MotionEvent.obtain(time, time, action, 0f, 0f, 0)
            event.source = InputDevice.SOURCE_TOUCHSCREEN
            view.dispatchTouchEvent(event)
            event.recycle()
        }
    }

    private fun command(line: String) {
        if (line == "reset") return remount(session.story.value)
        if (line.startsWith("story ")) {
            // Selecting the current story leaves its state alone.
            val id = line.substringAfter(' ')
            if (id != session.story.value && (id == PAD || stories.any { it.id == id })) remount(id)
            return
        }
        val parts = line.split(' ')
        val phase = parts[0].toInt()
        val x = parts[1].toFloat()
        val y = parts[2].toFloat()
        val id = parts[3].toInt()
        require(phase in 0..2 && x in 0f..1f && y in 0f..1f && id > 0)
        deliver(phase, x, y, id)
    }

    private fun remount(story: String) {
        if (down != null) return
        serial = 0
        dispatched = 0.0
        session.padState = PositionPadState()
        session.story.value = story
        generation.intValue++
        scheduleRecovery()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && ::pad.isInitialized) pad.invalidate()
    }

    private fun publishBounds(endpoint: String) {
        if (!pad.hasWindowFocus() || pad.isLayoutRequested) {
            main.postDelayed({ if (!closed) publishBounds(endpoint) }, 100)
            return
        }
        check(pad.isHardwareAccelerated && pad.resources.displayMetrics.density == SCALE.toFloat())
        val p = IntArray(2)
        pad.getLocationOnScreen(p)
        val bounds = "${p[0]} ${p[1]} ${pad.width} ${pad.height}"
        File(filesDir, "pending").apply {
            writeText("$bounds $endpoint")
            check(renameTo(File(filesDir, "bounds")))
        }
        Log.i("WhitStory", "Committed $bounds")
        lifecycleScope.launch {
            try {
                val socket = session.socket() ?: return@launch finish()
                // Exercise recreation after authentication on the same socket,
                // before the test can start sending input.
                if (intent.getBooleanExtra("recreate", false) && !session.testRecreated) {
                    session.testRecreated = true
                    recreate()
                    return@launch
                }
                client = socket
                // The replacement view needs its own ACTION_DOWN before it can
                // receive any queued moves or the release of an existing drag.
                session.contact?.let {
                    restoring = true
                    try {
                        deliver(0, it.x, it.y, it.id)
                    } finally {
                        restoring = false
                    }
                }
                if (useLayer) requestCrop() else pad.invalidate()
                scheduleRecovery()
                session.receive { line ->
                    command(line)
                    // After the first remount, exercise a view replacement
                    // with the browser pointer still down. As in a real one,
                    // this view can still be waiting for the next line.
                    if (generation.intValue == 1 && down != null && session.testRecreated &&
                        !session.testRecreatedDuringDrag) {
                        session.testRecreatedDuringDrag = true
                        recreate()
                    }
                }
                if (!closed) finish()
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                if (!closed && !isChangingConfigurations) {
                    Log.e("WhitStory", "Contact stream ended", e)
                    finish()
                }
            }
        }
    }

    private fun deliver(phase: Int, x: Float, y: Float, id: Int) {
        if (closed || (phase != 0 && down == null)) return
        val time = SystemClock.uptimeMillis()
        if (phase == 0) down = time
        val action = when (phase) {
            0 -> MotionEvent.ACTION_DOWN
            1 -> MotionEvent.ACTION_MOVE
            else -> MotionEvent.ACTION_UP
        }
        val p = IntArray(2)
        pad.getLocationInWindow(p)
        val event = MotionEvent.obtain(down!!, time, action,
            p[0] + (x * W).coerceAtMost(W - 1f), p[1] + (y * H).coerceAtMost(H - 1f), 0)
        event.source = InputDevice.SOURCE_TOUCHSCREEN
        serial = id
        dispatched = ms()
        try {
            dispatchTouchEvent(event)
        } finally {
            event.recycle()
        }
        if (phase == 2) down = null
        session.contact = if (down == null) null else StorySession.Contact(x, y, id)
        scheduleRecovery()
    }

    // At most one readback and one more request for the latest state.
    private fun scheduleRecovery() {
        main.removeCallbacks(retry)
        main.postDelayed(retry, 160)
        // Material ripples run on the render thread and end without a new
        // view draw. Look again after they fade. Only changed frames are sent.
        if (session.story.value != PAD) for (delay in longArrayOf(450, 1000)) main.postDelayed(retry, delay)
    }

    private fun requestCrop() {
        if (closed || client == null || !pad.isAttachedToWindow) return
        if (copying) {
            pending = true
            return
        }
        val id = serial
        val start = dispatched
        if (useLayer) {
            val snapshot = captureLayer ?: return
            copying = true
            snapshot(id, start)
            return
        }
        val p = IntArray(2)
        pad.getLocationInWindow(p)
        val rect = Rect(p[0], p[1], p[0]+W, p[1]+H)
        val target = image ?: Bitmap.createBitmap(W, H, Bitmap.Config.ARGB_8888)
        copying = true
        PixelCopy.request(window, rect, target, { status ->
            if (status == PixelCopy.SUCCESS) {
                publish(target, id, start)
            } else {
                Log.w("WhitStory", "PixelCopy failed with $status")
                completed(false)
            }
        }, worker)
    }

    // Android 15 and newer return a hardware bitmap from the layer. Only read
    // the pixels on the worker. Never read a RenderNode from that thread.
    private fun readLayer(bitmap: Bitmap, id: Int, start: Double) {
        if (closed) {
            bitmap.recycle()
            return
        }
        val readable = try {
            if (bitmap.config == Bitmap.Config.ARGB_8888) bitmap
            else checkNotNull(bitmap.copy(Bitmap.Config.ARGB_8888, false)).also { bitmap.recycle() }
        } catch (e: Exception) {
            Log.e("WhitStory", "Readback failed", e)
            main.post { finish() }
            return
        }
        publish(readable, id, start)
    }

    private fun publish(frame: Bitmap, id: Int, start: Double) {
        if (closed) return
        try {
            val sampled = ms()
            check(frame.width == W && frame.height == H)
            val last = previous
            if (last == null || !frame.sameAs(last)) {
                val socket = checkNotNull(client)
                synchronized(socket) {
                    if (closed) return
                    encoder.write(frame, socket, id, start, sampled)
                }
                if (last == null) Log.i("WhitStory", "Sent initial crop")
                previous = frame
                if (useLayer) last?.recycle() else image = last
            } else if (useLayer) frame.recycle()
        } catch (e: Exception) {
            if (!closed) Log.e("WhitStory", "Frame stream failed", e)
            main.post { finish() }
        } finally {
            completed(true)
        }
    }

    private fun completed(success: Boolean) {
        main.post {
            copying = false
            if (success) attempts = 0
            if (pending) {
                pending = false
                requestCrop()
            } else if (!success && ++attempts < 6) {
                main.postDelayed(retry, 50)
            }
        }
    }

    override fun onDestroy() {
        closed = true
        Log.i("WhitStory", "Closing, changing configuration=$isChangingConfigurations")
        File(filesDir, "bounds").delete()
        captureLayer = null
        main.removeCallbacksAndMessages(null)
        if (pad.viewTreeObserver.isAlive) pad.viewTreeObserver.removeOnPreDrawListener(draw)
        writer.quitSafely()
        trace.close()
        super.onDestroy()
    }
}

// The shared bridge accepts complete independent RGBA frames. Flat UI is
// inexpensive to encode as runs. Fall back to deflate for detailed images.
private class Encoder(private val portableColors: Boolean) {
    private val pixels = IntBuffer.allocate(W*H)
    private val packet = ByteBuffer.allocate(40+W*H*4+4096).order(ByteOrder.LITTLE_ENDIAN)
    private val raw by lazy { ByteBuffer.allocate(W*H*4).order(ByteOrder.nativeOrder()) }

    fun write(bitmap: Bitmap, socket: LocalSocket, id: Int, start: Double, sampled: Double) {
        val data = pixels.array()
        if (portableColors) {
            // apksim can store BGRA. Read logical ARGB colors and pack RGBA
            // explicitly so the bridge sees the same bytes on every renderer.
            bitmap.getPixels(data, 0, W, 0, 0, W, H)
            for (i in data.indices) {
                val argb = data[i]
                data[i] = (argb and 0xff00ff00.toInt()) or
                    ((argb and 0xff) shl 16) or ((argb ushr 16) and 0xff)
            }
        } else {
            pixels.clear()
            bitmap.copyPixelsToBuffer(pixels)
        }
        packet.clear()
        packet.position(40)
        packet.putInt(0x31454c52)
        var i = 0
        while (i < data.size) {
            if (packet.remaining() < 8) {
                raw.clear()
                if (portableColors) raw.asIntBuffer().put(data) else bitmap.copyPixelsToBuffer(raw)
                val compressor = Deflater(1)
                try {
                    compressor.setInput(raw.array())
                    compressor.finish()
                    packet.position(40)
                    val n = compressor.deflate(packet.array(), 40, packet.remaining())
                    check(compressor.finished())
                    packet.position(40+n)
                } finally {
                    compressor.end()
                }
                break
            }
            val begin = i
            val pixel = data[i++]
            while (i < data.size && data[i] == pixel) i++
            packet.putInt(i-begin).putInt(pixel)
        }
        val length = packet.position()
        packet.position(0)
        packet.putInt(W).putInt(H).putInt(length-40).putInt(id)
            .putDouble(start).putDouble(sampled).putDouble(ms())
        socket.outputStream.write(packet.array(), 0, length)
    }
}
