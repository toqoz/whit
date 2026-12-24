import uniffi.whit_canvas.*
import uniffi.whit_catalog.*

fun main() {
    checkCanvasLayers()
    checkPendingTurn()
    checkFields()
    if (System.getenv("WHIT_BENCH") == "1") benchmarkCanvas()
    checkLoading()
    checkRows()
    checkReactive()
    checkSnapshots()
    checkPool()
    checkFieldText()
    checkCommands()
    checkWorkers()
    checkStartup()
    checkPaging()
    checkPosition()
    checkForward()
    checkDirectory()
    checkManualModel()
    SearchStore(8u).use { catalog ->
        val a = catalog.observe("ru", 0u, true)
        check(catalog.runOne())
        val initial = a.snapshot(null)!!
        check(initial.payload == SearchPayload.Updated(listOf("Ruby", "Rust")))
        check(initial.phase == SearchPhase.IDLE)
        val revision = initial.revision!!

        a.setKey("rust")
        val b = catalog.observe("rust", 0u, true)
        val pending = a.snapshot(revision)!!
        check(pending.previous && pending.payload == SearchPayload.Unchanged)
        check(b.snapshot(null)?.payload == SearchPayload.Missing)
        check(catalog.runOne() && !catalog.runOne())
        check(catalog.takeChanged().toSet() == setOf(a.token(), b.token()))

        val current = b.snapshot(null)!!
        check(current.payload == SearchPayload.Updated(listOf("Rust")))
        check(a.snapshot(revision)?.payload == current.payload)
        catalog.refresh()
        check(catalog.runOne())
        check(b.snapshot(current.revision)?.payload == SearchPayload.Unchanged)
        check(b.snapshot(null)?.payload == current.payload)

        a.setKey("x".repeat(65))
        check(catalog.runOne())
        val failed = a.snapshot(current.revision)!!
        check(failed.previous && failed.error == SearchFailure.PREFIX_TOO_LONG)
        check(failed.payload == SearchPayload.Unchanged)
        a.unsubscribe()
        b.unsubscribe()
        catalog.refresh()
        check(a.snapshot(null) == null)
        check(catalog.takeChanged().isEmpty() && catalog.wakeAfterMs() == null)
        a.close()
        b.close()

        check(catalog.prefetch("sw"))
        check(catalog.runOne())
        catalog.observe("sw", 0u, false).use { warm ->
            check(warm.snapshot(null)?.payload == SearchPayload.Updated(listOf("Swift")))
            check(!catalog.runOne())
            warm.unsubscribe()
        }
    }
    println("Kotlin bridge passed")
}

private fun checkCanvasLayers() = PrismScreen().use { screen ->
    val initial = screen.resize(720.0, 480.0, 1.0)!!
    val front = initial.canvas
    check(screen.adopt(front.revision) == null)
    val toggled = screen.toggle()!!
    val back = toggled.canvas
    check(front.readingOrder == listOf("panel", "answer") && front.readingOrder == back.readingOrder)
    check(front.layers.size == 4 && back.layers.size == 3)
    val background = front.layers[0] as CanvasLayer.Draw
    val stripe = front.layers[2] as CanvasLayer.Draw
    check(back.layers[0] == CanvasLayer.Draw(background.commands + stripe.commands))
    check(front.layers[1] == back.layers[1] && front.layers[3] == back.layers[2])
    check(initial.triangles.isNotEmpty() && initial.triangles == toggled.triangles)
    // The host is still showing front. Finish before it applies back.
    val press = screen.begin(front.revision, 360.0, 168.0)
    check(press != 0L && screen.endDrag(press, front.revision, 450.0) == null)
    val final = screen.adopt(back.revision)!!
    check(final.angle == 2 && !final.front && final.triangles != toggled.triangles)
    check(screen.adopt(final.canvas.revision) == null)
    val next = screen.reset()!!.canvas
    check(next.scope != final.canvas.scope && screen.adjust(final.canvas.scope, 1) == null)
    check(screen.adopt(next.revision) == null)

    // Reverse 18 pixels (9 points at 2x) into a turn. Taking control must not finish the turn.
    val turn = screen.activate(next.scope, 0L, false)!!
    check(screen.adopt(turn.canvas.revision) == null)
    val partial = screen.tick(40L, false)!!
    check(screen.adopt(partial.canvas.revision) == null)
    val drag = screen.begin(partial.canvas.revision, 360.0, 168.0)
    val reversed = screen.drag(drag, partial.canvas.revision, 342.0)!!
    check(!reversed.animating)
    check(screen.adopt(reversed.canvas.revision) == null)
    val target = screen.cancel(drag)!!
    check(target.angle == 1 && target.triangles != reversed.triangles)
}

private fun checkPendingTurn() = PrismScreen().use { screen ->
    val initial = screen.resize(720.0, 480.0, 1.0)!!.canvas
    check(screen.adopt(initial.revision) == null)
    val turn = screen.activate(initial.scope, 0L, false)!!
    check(screen.adopt(turn.canvas.revision) == null)
    val partial = screen.tick(40L, false)!!
    check(screen.adopt(partial.canvas.revision) == null)

    // The turn's final pose reaches the screen between touch-down and the first move.
    val final = screen.tick(320L, false)!!
    val op = screen.begin(partial.canvas.revision, 360.0, 168.0)
    check(op != 0L && screen.adopt(final.canvas.revision) == null)
    val moved = screen.drag(op, final.canvas.revision, 378.0) ?: final
    check(moved.angle == 1 && moved.triangles == final.triangles)
    if (moved.canvas.revision != final.canvas.revision) {
        check(screen.adopt(moved.canvas.revision) == null)
    }
    check(screen.endDrag(op, moved.canvas.revision, 450.0)?.angle == 3)
}

private fun checkFields() = FieldsScreen().use { screen ->
    fun CanvasFrame.top(field: String) = layers.filterIsInstance<CanvasLayer.Slot>().single { it.id == field }.rect.top

    val initial = screen.resize(720.0, 480.0, 1.0)!!.canvas
    check(initial == dev.whit.catalog.fieldsPreviewFrame)
    check(initial.readingOrder == listOf("a", "divider", "b") && initial.top("a") < initial.top("b"))
    check(screen.adopt(initial.revision) == null)
    val lost = screen.swap()!!.canvas
    val retry = screen.discard(lost.revision)!!.canvas
    check(retry.revision > lost.revision && retry.readingOrder == initial.readingOrder)
    check(retry.top("a") > retry.top("b"))
    check(screen.adopt(lost.revision) == null)
    check(screen.adopt(retry.revision) == null)

    val hidden = screen.toggleFirst()!!.canvas
    val fresh = screen.reconnect()!!.canvas
    check(fresh.revision > hidden.revision && fresh.readingOrder == listOf("divider", "b"))
    check(screen.adopt(hidden.revision) == null)
    check(screen.toggleFirst() == null) // The fresh frame is still pending.
    val restored = screen.adopt(fresh.revision)!!.canvas
    check(restored.readingOrder == initial.readingOrder)
    check(screen.adopt(restored.revision) == null)
}

private fun benchmarkCanvas() = PrismScreen().use { screen ->
    val frame = screen.resize(720.0, 480.0, 1.0)!!.canvas
    check(screen.adopt(frame.revision) == null)
    val op = screen.begin(frame.revision, 360.0, 168.0)
    var shown = frame.revision
    val changed = LongArray(4000)
    val unchanged = LongArray(4000)
    for (i in changed.indices) {
        val x = if (i % 2 == 0) 450.0 else 360.0
        val start = System.nanoTime()
        val next = screen.drag(op, shown, x)!!
        check(screen.adopt(next.canvas.revision) == null)
        changed[i] = System.nanoTime() - start
        shown = next.canvas.revision
        check(next.triangles.isNotEmpty())
        val repeatStart = System.nanoTime()
        check(screen.drag(op, shown, x) == null)
        unchanged[i] = System.nanoTime() - repeatStart
    }
    check(screen.endDrag(op, shown, 360.0) == null)
    for ((name, samples) in listOf("drag + adopt" to changed, "unchanged drag" to unchanged)) {
        val t = samples.drop(1000).sorted()
        println("Kotlin $name p50/p95/p99 ns: ${t[1499]}/${t[2849]}/${t[2969]}")
    }
}
