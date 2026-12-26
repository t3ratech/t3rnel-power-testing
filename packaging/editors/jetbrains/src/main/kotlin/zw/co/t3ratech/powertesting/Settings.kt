package zw.co.t3ratech.powertesting

import com.intellij.credentialStore.CredentialAttributes
import com.intellij.credentialStore.generateServiceName
import com.intellij.ide.passwordSafe.PasswordSafe
import com.intellij.ide.util.PropertiesComponent
import com.intellij.openapi.options.BoundConfigurable
import com.intellij.openapi.ui.DialogPanel
import com.intellij.ui.dsl.builder.bindText
import com.intellij.ui.dsl.builder.columns
import com.intellij.ui.dsl.builder.panel

/** The address is kept for this computer, not for a project, so opening a project cannot redirect the token. */
object Settings {
    const val DEFAULT_ADDRESS = "http://127.0.0.1:8080"
    private const val ADDRESS = "zw.co.t3ratech.powertesting.address"
    private val tokenKey = CredentialAttributes(generateServiceName("T3rnel Power Testing", "engine token"))

    var address: String
        get() = PropertiesComponent.getInstance().getValue(ADDRESS, DEFAULT_ADDRESS)
        set(value) = PropertiesComponent.getInstance().setValue(ADDRESS, value.trim(), DEFAULT_ADDRESS)

    var token: String
        get() = PasswordSafe.instance.getPassword(tokenKey) ?: ""
        set(value) = PasswordSafe.instance.setPassword(tokenKey, value.trim().ifEmpty { null })

    /** Reads the password store: call it away from the user interface. */
    fun engine() = Engine(address, token)
}

class SettingsPage : BoundConfigurable("Power Testing") {
    override fun createPanel(): DialogPanel = panel {
        row("Address of the engine:") { textField().columns(30).bindText(Settings::address) }
        row("Token:") {
            passwordField().columns(30).bindText(Settings::token)
                .comment("Only when your engine asks for one (T3PT_API_TOKEN). It is kept in the IDE's password store.")
        }
    }
}
