package dev.whit.stories

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Rect
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.util.Log
import android.view.Gravity
import android.view.InputDevice
import android.view.MotionEvent
import android.view.PixelCopy
import android.view.ViewTreeObserver
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.platform.ComposeView
import java.io.File
import java.io.PrintWriter
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.IntBuffer
import java.util.UUID
import java.util.zip.Deflater
import kotlin.concurrent.thread

private const val W = 960
private const val H = 576
private fun ms() = SystemClock.elapsedRealtimeNanos() / 1e6

// This is a dedicated fixture. It can only see its own window and has no
// Internet, input injection or screen capture permission.
class StoryActivity : ComponentActivity() {
    private lateinit var pad: ComposeView
    private lateinit var server: LocalServerSocket
    private lateinit var trace: PrintWriter
    private val main = Handler(Looper.getMainLooper())
    private val writer = HandlerThread("whit-crop").apply { start() }
    private val worker = Handler(writer.looper)
    private val encoder = Encoder()
    private var image = Bitmap.createBitmap(W, H, Bitmap.Config.ARGB_8888)
    private var previous: Bitmap? = null
    private val generation = mutableIntStateOf(0)
    @Volatile private var connection: LocalSocket? = null
    @Volatile private var client: LocalSocket? = null
    @Volatile private var closed = false
    private var serial = 0
    private var down: Long? = null
    private var dispatched = 0.0
    private var copying = false
    private var pending = false
    private var attempts = 0
    private val retry = Runnable { requestCrop() }
    private val draw = ViewTreeObserver.OnPreDrawListener {
        // The renderer collects these callbacks before it calls onDraw.
        if (client != null) pad.viewTreeObserver.registerFrameCommitCallback { requestCrop() }
        true
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setShowWhenLocked(true)
        setTurnScreenOn(true)
        val token = requireNotNull(intent.getStringExtra("session"))
        require(token.matches(Regex("[0-9a-f]{32}")))
        // Android can recreate the Activity while the previous accept() is
        // still unwinding. Give each instance its own rendezvous point.
        val endpoint = "whit_" + UUID.randomUUID()
        server = LocalServerSocket(endpoint)
        trace = File(filesDir, "contacts.csv").printWriter()
        val surround = FrameLayout(this).apply { setBackgroundColor(Color.MAGENTA) }
        pad = ComposeView(this).apply {
            setContent {
                key(generation.intValue) {
                    PositionPad { phase, x, y ->
                        trace.println("$serial,$phase,$x,$y,${ms()},${generation.intValue}")
                        trace.flush()
                    }
                }
            }
        }
        surround.addView(pad, FrameLayout.LayoutParams(W, H, Gravity.CENTER))
        setContentView(surround)
        pad.viewTreeObserver.addOnPreDrawListener(draw)
        // A posted runnable can run while boot-time insets and keyguard
        // still obscure the Activity. Wait for a real foreground frame.
        val exerciseRecreate = savedInstanceState == null && intent.getBooleanExtra("recreate", false)
        if (exerciseRecreate) {
            pad.post { if (!closed) recreate() }
        } else {
            val ready = object : ViewTreeObserver.OnPreDrawListener {
                override fun onPreDraw(): Boolean {
                    if (!pad.hasWindowFocus() || pad.width != W || pad.height != H) return true
                    pad.viewTreeObserver.removeOnPreDrawListener(this)
                    pad.viewTreeObserver.registerFrameCommitCallback {
                        if (!closed) publishBounds(endpoint)
                    }
                    return true
                }
            }
            pad.viewTreeObserver.addOnPreDrawListener(ready)
        }
        thread(name = "whit-contacts") {
            try {
                val socket = server.accept()
                connection = socket
                if (closed) {
                    socket.close()
                    return@thread
                }
                val input = socket.inputStream.bufferedReader()
                if (input.readLine() != token || closed) {
                    socket.close()
                    return@thread
                }
                Log.i("WhitStory", "Bridge connected")
                client = socket
                main.post {
                    pad.invalidate()
                    scheduleRecovery()
                }
                while (!closed) {
                    val line = input.readLine() ?: break
                    if (line == "reset") {
                        main.post {
                            if (down == null) {
                                serial = 0
                                dispatched = 0.0
                                generation.intValue++
                                scheduleRecovery()
                            }
                        }
                        continue
                    }
                    val parts = line.split(' ')
                    val phase = parts[0].toInt()
                    val x = parts[1].toFloat()
                    val y = parts[2].toFloat()
                    val id = parts[3].toInt()
                    require(phase in 0..2 && x in 0f..1f && y in 0f..1f && id > 0)
                    main.post { deliver(phase, x, y, id) }
                }
            } catch (e: Exception) {
                if (!closed) Log.e("WhitStory", "Input stream failed", e)
            } finally {
                main.post { if (!closed) finish() }
            }
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && ::pad.isInitialized) pad.invalidate()
    }

    private fun publishBounds(endpoint: String) {
        check(pad.isHardwareAccelerated && pad.resources.displayMetrics.density == 3f)
        val p = IntArray(2)
        pad.getLocationOnScreen(p)
        val bounds = "${p[0]} ${p[1]} ${pad.width} ${pad.height}"
        File(filesDir, "pending").apply {
            writeText("$bounds $endpoint")
            check(renameTo(File(filesDir, "bounds")))
        }
        Log.i("WhitStory", "Committed $bounds")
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
        scheduleRecovery()
    }

    // Commit callbacks drive normal updates. One trailing read covers a missed
    // notification. The same bitmap is never written while it is being encoded.
    private fun scheduleRecovery() {
        main.removeCallbacks(retry)
        main.postDelayed(retry, 160)
    }

    private fun requestCrop() {
        if (closed || client == null || !pad.isAttachedToWindow) return
        if (copying) {
            pending = true
            return
        }
        val p = IntArray(2)
        pad.getLocationInWindow(p)
        val rect = Rect(p[0], p[1], p[0]+W, p[1]+H)
        val id = serial
        val start = dispatched
        copying = true
        PixelCopy.request(window, rect, image, { status ->
            if (closed) return@request
            try {
                if (status == PixelCopy.SUCCESS) {
                    val sampled = ms()
                    // A lift often changes just the dot at the bottom of the
                    // image. Avoid scanning a long IntArray prefix on ART.
                    val last = previous
                    if (last == null || !image.sameAs(last)) {
                        encoder.write(image, client!!, id, start, sampled)
                        if (last == null) Log.i("WhitStory", "Sent initial crop")
                        previous = image
                        image = last ?: Bitmap.createBitmap(W, H, Bitmap.Config.ARGB_8888)
                    }
                } else {
                    Log.w("WhitStory", "PixelCopy failed with $status")
                }
            } catch (e: Exception) {
                if (!closed) Log.e("WhitStory", "Frame stream failed", e)
                main.post { finish() }
            } finally {
                main.post {
                    copying = false
                    if (status == PixelCopy.SUCCESS) attempts = 0
                    if (pending) {
                        pending = false
                        requestCrop()
                    } else if (status != PixelCopy.SUCCESS && ++attempts < 6) {
                        main.postDelayed(retry, 50)
                    }
                }
            }
        }, worker)
    }

    override fun onDestroy() {
        closed = true
        main.removeCallbacksAndMessages(null)
        if (pad.viewTreeObserver.isAlive) pad.viewTreeObserver.removeOnPreDrawListener(draw)
        connection?.close()
        // Closing a file descriptor alone can leave accept() blocked on Linux.
        runCatching { Os.shutdown(server.fileDescriptor, OsConstants.SHUT_RDWR) }
        server.close()
        writer.quitSafely()
        trace.close()
        super.onDestroy()
    }
}

// The shared bridge accepts complete independent RGBA frames. Flat UI is
// inexpensive to encode as runs. Fall back to deflate for detailed images.
private class Encoder {
    private val pixels = IntBuffer.allocate(W*H)
    private val packet = ByteBuffer.allocate(40+W*H*4+4096).order(ByteOrder.LITTLE_ENDIAN)
    private val raw by lazy { ByteBuffer.allocate(W*H*4).order(ByteOrder.nativeOrder()) }

    fun write(bitmap: Bitmap, socket: LocalSocket, id: Int, start: Double, sampled: Double) {
        pixels.clear()
        bitmap.copyPixelsToBuffer(pixels)
        val data = pixels.array()
        packet.clear()
        packet.position(40)
        packet.putInt(0x31454c52)
        var i = 0
        while (i < data.size) {
            if (packet.remaining() < 8) {
                raw.clear()
                bitmap.copyPixelsToBuffer(raw)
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
