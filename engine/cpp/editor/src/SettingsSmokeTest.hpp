#ifndef COREVERSE_EDITOR_SETTINGSSMOKETEST_HPP
#define COREVERSE_EDITOR_SETTINGSSMOKETEST_HPP

namespace editor {

/// The automated test of the Project Settings dialog (`editor --smoke-settings`): the real ProjectSettingsDialog on a
/// ProjectService with a project created in a throw-away folder, driven the way its widgets and buttons are. It checks
/// what each tab shows and saves (the manifest's description and author, the project's and the user's settings, the
/// effective settings, the build configuration of each platform), that the project events follow, that edits stay in
/// the dialog and the wrong field is marked when the project system refuses a value (with its `CV-PROJ-*` code), that a
/// tab that fails does not stop the others from being saved, that edits of one platform's build configuration survive
/// switching to another, and that Revert goes back to the files. Every tab is rendered once.
///
/// Needs a QApplication and a Qt platform, no GPU, no VFS. Returns 0 if every check passed, 1 otherwise, and prints
/// each failed check to stderr.
[[nodiscard]] int RunSettingsSmokeTest();

} // namespace editor

#endif // COREVERSE_EDITOR_SETTINGSSMOKETEST_HPP
