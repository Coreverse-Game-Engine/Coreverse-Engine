#ifndef COREVERSE_EDITOR_SHELLSMOKETEST_HPP
#define COREVERSE_EDITOR_SHELLSMOKETEST_HPP

namespace editor {

/// The automated test of the editor's project shell (`editor --smoke-shell`): a real ProjectService with a project
/// created in a throw-away folder and the VFS started for it, a plain QMainWindow, and the real ProjectShell and
/// ProjectPanel on it. It checks the File and View menus, the Project dock (the project's information and its folders
/// listed through the VFS, one level at a time), the status bar, the Open Recent menu, and every way to leave for
/// another project - which must fill in the RestartRequest with the right arguments and quit, never switch in place -
/// including the New Project case, where the project manager has already moved on to the new project while the panel
/// must keep showing this editor's own. A shell without a project service is checked too.
///
/// Needs a QApplication and a Qt platform, no GPU. Starts the VFS, so it runs in a process of its own. Returns 0 if
/// every check passed, 1 otherwise, and prints each failed check to stderr.
[[nodiscard]] int RunShellSmokeTest();

} // namespace editor

#endif // COREVERSE_EDITOR_SHELLSMOKETEST_HPP
