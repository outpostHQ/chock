// The plugin in the IDE: it starts chock, and the IDE shows a warning on a copy while you type.
package chock

import com.intellij.openapi.command.WriteCommandAction
import com.intellij.openapi.fileEditor.FileDocumentManager
import com.intellij.openapi.fileEditor.FileEditorManager
import com.intellij.platform.lsp.api.LspServerManager
import com.intellij.platform.lsp.api.LspServerState
import com.intellij.testFramework.PlatformTestUtil
import com.intellij.testFramework.builders.EmptyModuleFixtureBuilder
import com.intellij.testFramework.fixtures.CodeInsightTestFixture
import com.intellij.testFramework.fixtures.IdeaTestFixtureFactory
import com.intellij.testFramework.fixtures.impl.TempDirTestFixtureImpl
import com.intellij.testFramework.UsefulTestCase

private const val COPY = """fn total(price: u32, tax: u32) -> u32 {
    let total = price + tax;
    if total > 100 { return total - 10; }
    total * 3
}
"""

class ChockLspTest : UsefulTestCase() {
    private lateinit var fixture: CodeInsightTestFixture

    override fun setUp() {
        super.setUp()
        val factory = IdeaTestFixtureFactory.getFixtureFactory()
        val project = factory.createFixtureBuilder(name)
        fixture = factory.createCodeInsightFixture(project.fixture, TempDirTestFixtureImpl())
        project.addModule(EmptyModuleFixtureBuilder::class.java).addContentRoot(fixture.tempDirPath)
        fixture.setUp()
    }

    override fun tearDown() {
        try {
            fixture.tearDown()
        } finally {
            super.tearDown()
        }
    }

    /** What `ask` gives, asked again until `wanted` holds or 30 s pass. */
    private fun <T> waited(wanted: (T) -> Boolean, ask: () -> T): T {
        val deadline = System.nanoTime() + 30_000_000_000
        var said: T
        do {
            PlatformTestUtil.dispatchAllEventsInIdeEventQueue()
            said = ask()
            if (wanted(said)) return said
            Thread.sleep(100)
        } while (System.nanoTime() < deadline)
        return said
    }

    /** The warnings that chock gives, asked again until `wanted` holds or 30 s pass. */
    private fun warnings(wanted: (List<String>) -> Boolean): List<String> =
        waited(wanted) { fixture.doHighlighting().mapNotNull { it.description }.filter { it.startsWith("copied code") } }

    fun testACopyHasAWarningAndAnActionThatOpensTheOtherPlace() {
        fixture.addFileToProject("b.rs", COPY)
        val kept = fixture.addFileToProject("a.rs", COPY).virtualFile
        fixture.openFileInEditor(kept)
        val servers = LspServerManager.getInstance(fixture.project)
        val running = {
            servers.getServersForProvider(ChockLspProvider::class.java).any { it.state == LspServerState.Running }
        }
        PlatformTestUtil.waitWithEventsDispatching("chock lsp did not start", running, 30)
        assertEquals(listOf("copied code (identical): also at b.rs:1-5"), warnings { it.isNotEmpty() })
        val title = "Open the copy at b.rs:1-5"
        val actions = waited({ found -> found.any { it.text == title } }) { fixture.availableIntentions }
        val other = fixture.findFileInTempDir("b.rs")
        val shown = { FileEditorManager.getInstance(fixture.project).selectedFiles.contains(other) }
        assertFalse(shown())
        fixture.launchAction(actions.first { it.text == title })
        PlatformTestUtil.waitWithEventsDispatching("the action did not open b.rs", shown, 30)
        fixture.openFileInEditor(kept)
        val document = FileDocumentManager.getInstance().getDocument(kept) ?: error("no document")
        WriteCommandAction.runWriteCommandAction(fixture.project) { document.setText("fn other() {}\n") }
        assertEquals(emptyList<String>(), warnings { it.isEmpty() })
    }

    fun testTheProgramIsChockUnlessChockNamesAnother() {
        assertEquals("chock", program(emptyMap()))
        assertEquals("chock", program(mapOf("CHOCK" to " ")))
        assertEquals("/bin/chock", program(mapOf("CHOCK" to "/bin/chock")))
    }
}
