#ifndef COREVERSE_EDITOR_UI_UNSAVEDCHANGESGUARD_HPP
#define COREVERSE_EDITOR_UI_UNSAVEDCHANGESGUARD_HPP

#include <QMap>
#include <QObject>
#include <QString>
#include <QStringList>
#include <functional>

class QWidget;

namespace editor {

/// The editor's one answer to "may I leave now?": things that can hold changes that are not saved (a settings dialog
/// today, a scene or a prefab later) register themselves as *sources*, and everything that ends or restarts the editor
/// - Exit, the window's close button, opening another project, Close Project - asks `confirmProceed()` first.
///
/// With nothing unsaved it answers yes without asking. Otherwise it asks once, naming every source that has changes:
/// **Save** saves them all (and refuses to go on if any of them cannot be saved, so nothing is lost silently),
/// **Discard** goes on without saving,
/// **Cancel** stays. The question is replaceable (setPrompt), which is how the tests answer it.
class UnsavedChangesGuard : public QObject
{
    Q_OBJECT

public:
    enum class Choice { Save, Discard, Cancel };

    struct Source {
        QString name;                  ///< What the person sees in the question, e.g. "Project Settings".
        std::function<bool()> isDirty; ///< Are there unsaved changes?
        std::function<bool()> save;    ///< Saves them; `false` if that failed (the source says why itself).
    };

    using Prompt = std::function<Choice(QWidget* parent, const QStringList& names)>;

    explicit UnsavedChangesGuard(QObject* parent = nullptr);

    /// Registers a source; returns the id to give to removeSource().
    int addSource(const Source& source);
    void removeSource(int id);

    /// The names of the sources that have unsaved changes, in the order they were registered.
    [[nodiscard]] QStringList dirtyNames() const;
    [[nodiscard]] bool hasUnsavedChanges() const;

    /// Replaces the question (the default is a message box with Save / Discard / Cancel).
    void setPrompt(Prompt prompt);

    /// `true` if it is fine to go on: nothing was unsaved, or the answer was Discard, or it was Save and everything
    /// saved. `false` to stay (Cancel, or a source that could not be saved; lastProblem() names them).
    [[nodiscard]] bool confirmProceed(QWidget* parent);

    /// The sources that could not be saved the last time confirmProceed() was told to save; empty if all could.
    [[nodiscard]] const QStringList& lastProblem() const noexcept
    {
        return m_lastProblem;
    }

private:
    QMap<int, Source> m_sources;
    int m_nextId = 1;
    Prompt m_prompt;
    QStringList m_lastProblem;
};

} // namespace editor

#endif // COREVERSE_EDITOR_UI_UNSAVEDCHANGESGUARD_HPP
