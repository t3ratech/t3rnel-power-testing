package zw.co.t3ratech.powertesting

import com.google.gson.JsonObject
import com.google.gson.JsonParser
import java.io.IOException
import java.net.URI
import java.net.URLEncoder
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration

class EngineException(message: String) : IOException(message)

/** The engine's HTTP API. It reads only. */
class Engine(private val address: String, private val token: String?) {
    // The token must not follow a redirect to another address.
    private val http = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).followRedirects(HttpClient.Redirect.NEVER).build()

    private fun get(path: String): JsonObject {
        val uri = try { URI(address.trimEnd('/') + path) } catch (e: Exception) { throw EngineException("The address of the engine is not valid") }
        if (uri.scheme != "http" && uri.scheme != "https") throw EngineException("The address must start with http:// or https://")
        val request = HttpRequest.newBuilder(uri).timeout(Duration.ofSeconds(10)).header("Accept", "application/json")
        if (!token.isNullOrBlank()) request.header("Authorization", "Bearer $token")
        val answer = try {
            http.send(request.build(), HttpResponse.BodyHandlers.ofString())
        } catch (e: IOException) {
            throw EngineException("${uri.scheme}://${uri.authority} does not answer. Start it with t3pt-server.")
        }
        return when (answer.statusCode()) {
            200 -> JsonParser.parseString(answer.body()).asJsonObject
            401, 403 -> throw EngineException("The engine did not accept the token. Set it under Settings, Tools, Power Testing.")
            else -> throw EngineException("The engine answered ${answer.statusCode()}")
        }
    }

    private fun items(path: String, name: String) = get(path).getAsJsonArray(name).map { it.asJsonObject }

    fun projects(): List<Project> = items("/api/v1/projects", "projects").map { Project(it.text("id"), it.text("name")) }

    /** Newest first. */
    fun runs(project: Project): List<Run> = items("/api/v1/projects/${enc(project.id)}/runs", "runs")
        .sortedByDescending { it.text("created_at") }
        .map { Run(it.text("id"), project.id, it.text("name"), it.text("state"), it.text("cycle"), it.text("max_cycles")) }

    /** Open findings before closed ones, the worst first. */
    fun findings(run: Run): List<Finding> = items("/api/v1/projects/${enc(run.projectId)}/findings?run_id=${enc(run.id)}", "findings")
        .map { f ->
            Finding(f.text("id"), f.text("title"), f.text("description"), f.text("severity"), f.text("status"),
                f.getAsJsonArray("repro")?.map { it.asString } ?: emptyList())
        }
        .sortedWith(compareBy({ !it.open }, { SEVERITIES.indexOf(it.severity) }, { it.title }))
}

private val SEVERITIES = listOf("critical", "high", "medium", "low")
private val CLOSED = setOf("rejected", "fixed", "waived", "duplicate")

private fun enc(value: String) = URLEncoder.encode(value, Charsets.UTF_8)
private fun JsonObject.text(name: String): String = get(name)?.takeUnless { it.isJsonNull }?.asString ?: ""

data class Project(val id: String, val name: String) {
    override fun toString() = name
}

data class Run(val id: String, val projectId: String, val name: String, val state: String, val cycle: String, val maxCycles: String) {
    override fun toString() = "$name ($state, cycle $cycle of $maxCycles)"
}

data class Finding(val id: String, val title: String, val description: String, val severity: String, val status: String, val steps: List<String>) {
    val open get() = status !in CLOSED
    override fun toString() = "$title ($severity, $status)"

    fun page() = buildString {
        append(title).append("\n\nSeverity: ").append(severity).append("\nStatus: ").append(status).append("\nID: ").append(id)
        append("\n\n").append(description)
        if (steps.isNotEmpty()) {
            append("\n\nSteps to see it again\n")
            steps.forEachIndexed { i, step -> append(i + 1).append(". ").append(step).append('\n') }
        }
    }
}
