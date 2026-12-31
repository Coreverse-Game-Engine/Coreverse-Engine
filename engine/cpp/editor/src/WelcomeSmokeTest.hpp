#ifndef COREVERSE_EDITOR_WELCOMESMOKETEST_HPP
#define COREVERSE_EDITOR_WELCOMESMOKETEST_HPP

namespace editor {

/// The automated test of the welcome screen (`editor --smoke-welcome`): builds the real WelcomeDialog and
/// NewProjectDialog on a ProjectService with a list of recent projects kept in memory, in a throw-away folder under the
/// temporary directory, and drives them the way the buttons do - without showing anything on screen that needs a
/// person. It checks the New Project input rules and the create/failure paths, opening a project (a missing folder, a
/// folder that is not a project, one that opens clean, one that opens with warnings and the Continue / Back choice),
/// and the list (forget, remove missing, clear), and renders both dialogs once into an image so the drawing code runs
/// too.
///
/// Needs a QApplication (the editor's own) and a Qt platform; no GPU. Returns 0 if every check passed, 1 otherwise, and
/// prints each failed check to stderr.
[[nodiscard]] int RunWelcomeSmokeTest();

} // namespace editor

#endif // COREVERSE_EDITOR_WELCOMESMOKETEST_HPP
