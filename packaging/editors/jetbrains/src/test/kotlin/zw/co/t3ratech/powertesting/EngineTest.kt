package zw.co.t3ratech.powertesting

import com.sun.net.httpserver.HttpServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.net.InetSocketAddress

class EngineTest {
    private fun serve(status: Int, body: String, location: String? = null, run: (String, List<String>) -> Unit) {
        val seen = mutableListOf<String>()
        val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        server.createContext("/") { x ->
            seen += "${x.requestURI} ${x.requestHeaders.getFirst("Authorization")}"
            location?.let { x.responseHeaders.add("Location", it) }
            x.sendResponseHeaders(status, body.toByteArray().size.toLong())
            x.responseBody.use { it.write(body.toByteArray()) }
        }
        server.start()
        try { run("http://127.0.0.1:${server.address.port}", seen) } finally { server.stop(0) }
    }

    @Test fun `lists the worst open findings of a run first`() = serve(200, """{"findings":[
        {"id":"1","title":"A","description":"","severity":"critical","status":"fixed","repro":[]},
        {"id":"2","title":"B","description":"","severity":"low","status":"candidate","repro":["Pay"]},
        {"id":"3","title":"C","description":"","severity":"high","status":"confirmed"}]}""") { address, seen ->
        val found = Engine(address, "secret").findings(Run("r&1", "p/1", "first", "running", "1", "2"))
        assertEquals(listOf("3", "2", "1"), found.map { it.id })
        assertTrue(found[1].page().contains("1. Pay"))
        assertEquals(listOf("/api/v1/projects/p%2F1/findings?run_id=r%261 Bearer secret"), seen)
    }

    @Test fun `says when the engine is off or wants a token, and never follows a redirect`() {
        assertTrue(assertThrows(EngineException::class.java) { Engine("http://127.0.0.1:9", null).projects() }.message!!.contains("does not answer"))
        serve(401, "{}") { address, _ -> assertTrue(assertThrows(EngineException::class.java) { Engine(address, null).projects() }.message!!.contains("token")) }
        serve(200, """{"projects":[]}""") { other, seen ->
            serve(302, "", other) { address, _ -> assertThrows(EngineException::class.java) { Engine(address, "secret").projects() } }
            assertTrue(seen.isEmpty())
        }
        assertThrows(EngineException::class.java) { Engine("file:///etc", null).projects() }
    }

    /** Against a running engine that holds one reported finding; CI starts it. */
    @Test fun `lists the findings of a run of a real engine`() {
        val address = System.getenv("T3PT_API")
        assumeTrue(address != null)
        val engine = Engine(address, System.getenv("T3PT_TOKEN"))
        val project = FindingsView.children(engine, null).single() as Project
        val run = FindingsView.children(engine, project).single() as Run
        assertEquals(listOf("Order paid twice"), FindingsView.children(engine, run).map { (it as Finding).title })
    }
}
