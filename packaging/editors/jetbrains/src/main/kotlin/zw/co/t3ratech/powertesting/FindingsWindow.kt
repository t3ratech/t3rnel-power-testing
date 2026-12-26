package zw.co.t3ratech.powertesting

import com.intellij.icons.AllIcons
import com.intellij.ide.BrowserUtil
import com.intellij.openapi.actionSystem.ActionUpdateThread
import com.intellij.openapi.actionSystem.AnAction
import com.intellij.openapi.actionSystem.AnActionEvent
import com.intellij.openapi.application.ApplicationManager
import com.intellij.openapi.options.ShowSettingsUtil
import com.intellij.openapi.project.DumbAware
import com.intellij.openapi.wm.ToolWindow
import com.intellij.openapi.wm.ToolWindowFactory
import com.intellij.ui.OnePixelSplitter
import com.intellij.ui.components.JBScrollPane
import com.intellij.ui.components.JBTextArea
import com.intellij.ui.content.ContentFactory
import com.intellij.ui.treeStructure.Tree
import com.intellij.util.ui.JBUI
import javax.swing.Icon
import javax.swing.event.TreeExpansionEvent
import javax.swing.event.TreeWillExpandListener
import javax.swing.tree.DefaultMutableTreeNode
import javax.swing.tree.DefaultTreeModel

class FindingsWindow : ToolWindowFactory, DumbAware {
    override fun createToolWindowContent(project: com.intellij.openapi.project.Project, toolWindow: ToolWindow) {
        val view = FindingsView(Settings::engine)
        toolWindow.setTitleActions(listOf(
            button("Refresh", AllIcons.Actions.Refresh) { view.refresh() },
            button("Open the Console", AllIcons.General.Web) { BrowserUtil.browse(Settings.address) },
            button("Settings", AllIcons.General.Settings) {
                ShowSettingsUtil.getInstance().showSettingsDialog(project, SettingsPage::class.java)
                view.refresh()
            },
        ))
        toolWindow.contentManager.addContent(ContentFactory.getInstance().createContent(view.component, "", false))
        view.refresh()
    }

    private fun button(name: String, icon: Icon, run: () -> Unit) = object : AnAction(name, null, icon), DumbAware {
        override fun actionPerformed(e: AnActionEvent) = run()
        override fun getActionUpdateThread() = ActionUpdateThread.EDT
    }
}

/** Projects, their runs, and the findings of a run, each level read from the engine when it is opened. */
class FindingsView(private val connect: () -> Engine) {
    private val root = DefaultMutableTreeNode()
    val model = DefaultTreeModel(root)
    private val tree = Tree(model).apply { isRootVisible = false; showsRootHandles = true }
    private val page = JBTextArea("Select a finding to read it.").apply {
        isEditable = false; lineWrap = true; wrapStyleWord = true; border = JBUI.Borders.empty(8)
    }
    val component = OnePixelSplitter(true, 0.6f).apply {
        firstComponent = JBScrollPane(tree)
        secondComponent = JBScrollPane(page)
    }

    init {
        tree.addTreeSelectionListener {
            ((tree.lastSelectedPathComponent as? DefaultMutableTreeNode)?.userObject as? Finding)?.let { page.text = it.page(); page.caretPosition = 0 }
        }
        tree.addTreeWillExpandListener(object : TreeWillExpandListener {
            override fun treeWillExpand(event: TreeExpansionEvent) = fill(event.path.lastPathComponent as DefaultMutableTreeNode)
            override fun treeWillCollapse(event: TreeExpansionEvent) = Unit
        })
    }

    fun refresh() {
        root.removeAllChildren()
        root.add(DefaultMutableTreeNode(WAITING))
        model.reload()
        fill(root)
    }

    private fun fill(node: DefaultMutableTreeNode) {
        if ((node.firstChild as? DefaultMutableTreeNode)?.userObject != WAITING) return
        val of = node.userObject
        ApplicationManager.getApplication().executeOnPooledThread {
            val found: List<Any> = try { children(connect(), of) } catch (e: EngineException) { listOf(e.message ?: "The engine failed") }
            ApplicationManager.getApplication().invokeLater {
                node.removeAllChildren()
                found.forEach { child ->
                    node.add(DefaultMutableTreeNode(child).apply { if (child is Project || child is Run) add(DefaultMutableTreeNode(WAITING)) })
                }
                model.nodeStructureChanged(node)
            }
        }
    }

    companion object {
        const val WAITING = "Loading..."

        fun children(engine: Engine, of: Any?): List<Any> = when (of) {
            is Project -> engine.runs(of).ifEmpty { listOf("No runs yet") }
            is Run -> engine.findings(of).ifEmpty { listOf("No findings") }
            else -> engine.projects().ifEmpty { listOf("This engine has no project yet") }
        }
    }
}
