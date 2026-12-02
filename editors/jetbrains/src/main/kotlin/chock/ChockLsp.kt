// Starts `chock lsp` for the files of the project, so that the IDE shows copied code while you
// type. The server knows which files it reads, and gives the diagnostics, actions and lenses.
package chock

import com.intellij.execution.configurations.GeneralCommandLine
import com.intellij.openapi.project.Project
import com.intellij.openapi.vfs.VirtualFile
import com.intellij.platform.lsp.api.LspServerSupportProvider
import com.intellij.platform.lsp.api.ProjectWideLspServerDescriptor

/** The chock program: `CHOCK` names it, or else `chock` on the `PATH`. */
internal fun program(environment: Map<String, String> = System.getenv()): String =
    environment["CHOCK"]?.takeIf { it.isNotBlank() } ?: "chock"

// The names from before 2026.1: later IDEs keep them working, and 2025.2 knows no other.
class ChockLspProvider : LspServerSupportProvider {
    override fun fileOpened(
        project: Project,
        file: VirtualFile,
        serverStarter: LspServerSupportProvider.LspServerStarter,
    ) {
        if (file.isInLocalFileSystem) {
            serverStarter.ensureServerStarted(ChockLsp(project))
        }
    }
}

private class ChockLsp(project: Project) : ProjectWideLspServerDescriptor(project, "chock") {
    override fun isSupportedFile(file: VirtualFile): Boolean = file.isInLocalFileSystem

    /** chock starts in the first folder that holds the project's files. */
    override fun createCommandLine(): GeneralCommandLine {
        val folder = roots.firstOrNull { it.isInLocalFileSystem }?.path ?: project.basePath
        return GeneralCommandLine(program(), "lsp").withWorkDirectory(folder)
    }
}
