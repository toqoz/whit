import uniffi.whit_catalog.*

fun main() {
    checkCanvasLayers()
    if (System.getenv("WHIT_BENCH") == "1") benchmarkCanvas()
    checkLoading()
    checkRows()
    checkReactive()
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

private fun checkCanvasLayers() {
    val screen = CanvasScreen()
    val front = screen.resize(720.0, 480.0, 1.0)!!
    check(screen.adopt(front.revision) == null)
    val back = screen.toggle()!!
    check(front.readingOrder == listOf(CanvasSlot.PANEL, CanvasSlot.ANSWER))
    check(front.readingOrder == back.readingOrder)
    check(front.layers.size == 4 && back.layers.size == 3)
    val background = front.layers[0] as CanvasLayer.Draw
    val stripe = front.layers[2] as CanvasLayer.Draw
    check(back.layers[0] == CanvasLayer.Draw(background.commands + stripe.commands))
    check(front.layers[1] == back.layers[1] && front.layers[3] == back.layers[2])
    check(front.triangles.isNotEmpty() && front.triangles == back.triangles)
    // The host is still showing front. Finish before it applies back.
    val press = screen.begin(front.revision, 360.0, 168.0)
    check(press != 0L && screen.endDrag(press, 450.0) == null)
    val final = screen.adopt(back.revision)!!
    check(final.angle == 2 && !final.front && final.triangles != back.triangles)
    check(screen.adopt(final.revision) == null)
    val next = screen.reset()!!
    check(next.scope != final.scope && screen.adjust(final.scope, 1) == null)
    check(screen.adopt(next.revision) == null)
    screen.close()
}

private fun benchmarkCanvas() = CanvasScreen().use { screen ->
    val frame = screen.resize(720.0, 480.0, 1.0)!!
    check(screen.adopt(frame.revision) == null)
    val op = screen.begin(frame.revision, 360.0, 168.0)
    val changed = LongArray(4000)
    val unchanged = LongArray(4000)
    for (i in changed.indices) {
        val x = if (i % 2 == 0) 450.0 else 360.0
        val start = System.nanoTime()
        val next = screen.drag(op, x)!!
        check(screen.adopt(next.revision) == null)
        changed[i] = System.nanoTime() - start
        check(next.triangles.isNotEmpty())
        val repeatStart = System.nanoTime()
        check(screen.drag(op, x) == null)
        unchanged[i] = System.nanoTime() - repeatStart
    }
    check(screen.endDrag(op, 360.0) == null)
    for ((name, samples) in listOf("drag + adopt" to changed, "unchanged drag" to unchanged)) {
        val t = samples.drop(1000).sorted()
        println("Kotlin $name p50/p95/p99 ns: ${t[1499]}/${t[2849]}/${t[2969]}")
    }
}
