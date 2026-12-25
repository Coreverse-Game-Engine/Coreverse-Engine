#include "ui/UnsavedChangesGuard.hpp"

#include <QMessageBox>
#include <QWidget>
#include <utility>

namespace editor {

namespace {

UnsavedChangesGuard::Choice AskWithMessageBox(QWidget* parent, const QStringList& names)
{
    QMessageBox box(
        QMessageBox::Warning,
        QObject::tr("Unsaved changes"),
        QObject::tr("There are unsaved changes in: %1").arg(names.join(QStringLiteral(", "))),
        QMessageBox::Save | QMessageBox::Discard | QMessageBox::Cancel,
        parent
    );
    box.setInformativeText(QObject::tr("Save them before going on?"));
    box.setDefaultButton(QMessageBox::Save);
    switch (box.exec()) {
        case QMessageBox::Save:
            return UnsavedChangesGuard::Choice::Save;
        case QMessageBox::Discard:
            return UnsavedChangesGuard::Choice::Discard;
        default:
            return UnsavedChangesGuard::Choice::Cancel;
    }
}

} // namespace

UnsavedChangesGuard::UnsavedChangesGuard(QObject* parent) : QObject(parent), m_prompt(AskWithMessageBox) {}

int UnsavedChangesGuard::addSource(Source source)
{
    const int id = m_nextId++;
    m_sources.insert(id, std::move(source));
    return id;
}

void UnsavedChangesGuard::removeSource(int id)
{
    m_sources.remove(id);
}

QStringList UnsavedChangesGuard::dirtyNames() const
{
    QStringList names;
    for (const Source& source : m_sources) {
        if (source.isDirty && source.isDirty()) {
            names << source.name;
        }
    }
    return names;
}

bool UnsavedChangesGuard::hasUnsavedChanges() const
{
    return !dirtyNames().isEmpty();
}

void UnsavedChangesGuard::setPrompt(Prompt prompt)
{
    m_prompt = prompt ? std::move(prompt) : Prompt(AskWithMessageBox);
}

bool UnsavedChangesGuard::confirmProceed(QWidget* parent)
{
    m_lastProblem.clear();
    const QStringList names = dirtyNames();
    if (names.isEmpty()) {
        return true;
    }
    switch (m_prompt(parent, names)) {
        case Choice::Cancel:
            return false;
        case Choice::Discard:
            return true;
        case Choice::Save:
            break;
    }
    for (const Source& source : m_sources) {
        if (source.isDirty && source.isDirty() && source.save && !source.save()) {
            m_lastProblem << source.name;
        }
    }
    return m_lastProblem.isEmpty();
}

} // namespace editor
