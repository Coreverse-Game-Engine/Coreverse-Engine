#include "ui/NewProjectDialog.hpp"

#include <QCheckBox>
#include <QDialogButtonBox>
#include <QDir>
#include <QFileDialog>
#include <QFileInfo>
#include <QFormLayout>
#include <QGroupBox>
#include <QHBoxLayout>
#include <QLabel>
#include <QLineEdit>
#include <QPushButton>
#include <QRegularExpression>
#include <QRegularExpressionValidator>
#include <QStandardPaths>
#include <QVBoxLayout>
#include <algorithm>
#include <array>
#include <optional>
#include <utility>

#include "project/ProjectService.hpp"

namespace editor {

namespace {

using cv_ffi::project::Platform;

/// The platforms in the order the dialog lists them.
struct PlatformEntry {
    Platform platform{};
    const char* label{};
};
constexpr std::array<PlatformEntry, 5> kPlatforms{
    {
        {.platform = Platform::Windows, .label = "Windows"},
        {.platform = Platform::Linux, .label = "Linux"},
        {.platform = Platform::MacOS, .label = "macOS"},
        {.platform = Platform::Android, .label = "Android"},
        {.platform = Platform::IOS, .label = "iOS"},
    },
};

/// Characters that cannot be in a folder name on some platform the editor runs on.
// QStringLiteral does not allocate
// NOLINTNEXTLINE(bugprone-throwing-static-initialization)
const QString kIllegalNameCharacters = QStringLiteral("<>:\"/\\|?*");

QString DefaultLocation()
{
    QString documents = QStandardPaths::writableLocation(QStandardPaths::DocumentsLocation);
    if (documents.isEmpty()) {
        documents = QDir::homePath();
    }
    return QDir(documents).filePath(QStringLiteral("Coreverse Projects"));
}

} // namespace

NewProjectDialog::NewProjectDialog(ProjectService& service, QWidget* parent)
    : QDialog(parent), m_service(service), m_name(new QLineEdit(this)), m_description(new QLineEdit(this)),
      m_author(new QLineEdit(this)), m_engineVersion(new QLineEdit(this)), m_preview(new QLabel(this)),
      m_error(new QLabel(this)), m_buttons(new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this))
{
    setWindowTitle(tr("New Project"));
    setModal(true);

    m_name->setPlaceholderText(tr("My Game"));
    m_name->setMaxLength(64);

    m_location = new QLineEdit(DefaultLocation(), this);
    auto* browse = new QPushButton(tr("Browse…"), this);
    browse->setAutoDefault(false);
    auto* locationRow = new QHBoxLayout;
    locationRow->setContentsMargins(0, 0, 0, 0);
    locationRow->addWidget(m_location, 1);
    locationRow->addWidget(browse);

    m_engineVersion->setPlaceholderText(tr("the version of this engine"));
    m_engineVersion->setValidator(
        new QRegularExpressionValidator(QRegularExpression(QStringLiteral("[0-9]{1,4}(\\.[0-9]{0,4}){0,2}")), this)
    );

    auto* form = new QFormLayout;
    form->addRow(tr("Name:"), m_name);
    form->addRow(tr("Create in:"), locationRow);
    form->addRow(tr("Description:"), m_description);
    form->addRow(tr("Author:"), m_author);
    form->addRow(tr("Engine version:"), m_engineVersion);

    auto* platformBox = new QGroupBox(tr("Prepare build files for"), this);
    auto* platformLayout = new QHBoxLayout(platformBox);
    for (const PlatformEntry& entry : kPlatforms) {
        auto* check = new QCheckBox(QString::fromLatin1(entry.label), platformBox);
        check->setChecked(true);
        platformLayout->addWidget(check);
        m_platformBoxes.push_back(check);
    }

    // the Qt parent owns the object
    // NOLINTNEXTLINE(clang-analyzer-cplusplus.NewDeleteLeaks)
    m_preview->setTextInteractionFlags(Qt::TextSelectableByMouse);
    m_preview->setWordWrap(true);

    m_error->setWordWrap(true);
    m_error->setStyleSheet(QStringLiteral("color: #c0392b;"));

    m_buttons->button(QDialogButtonBox::Ok)->setText(tr("Create"));

    auto* layout = new QVBoxLayout(this);
    layout->addLayout(form);
    layout->addWidget(platformBox);
    layout->addWidget(m_preview);
    layout->addWidget(m_error);
    layout->addWidget(m_buttons);

    connect(m_buttons, &QDialogButtonBox::accepted, this, &NewProjectDialog::accept);
    connect(m_buttons, &QDialogButtonBox::rejected, this, &NewProjectDialog::reject);
    connect(browse, &QPushButton::clicked, this, &NewProjectDialog::browseForLocation);
    for (QLineEdit* edit : {m_name, m_location, m_description, m_author, m_engineVersion}) {
        connect(edit, &QLineEdit::textChanged, this, &NewProjectDialog::updateState);
    }
    for (QCheckBox* box : m_platformBoxes) {
        connect(box, &QCheckBox::toggled, this, &NewProjectDialog::updateState);
    }

    updateState();
    resize(520, sizeHint().height());
}

// -- the fields -------------------------------------------------------------------------------------------

void NewProjectDialog::setProjectName(const QString& name)
{
    m_name->setText(name);
}

void NewProjectDialog::setLocation(const QString& folder)
{
    m_location->setText(folder);
}

void NewProjectDialog::setDescription(const QString& text)
{
    m_description->setText(text);
}

void NewProjectDialog::setAuthor(const QString& text)
{
    m_author->setText(text);
}

void NewProjectDialog::setEngineVersion(const QString& version)
{
    m_engineVersion->setText(version);
}

void NewProjectDialog::setPlatforms(cv_ffi::project::PlatformMask platforms)
{
    for (std::size_t index = 0; index < kPlatforms.size(); ++index) {
        m_platformBoxes.at(static_cast<qsizetype>(index))
            ->setChecked(cv_ffi::project::Contains(platforms, kPlatforms[index].platform));
    }
}

QString NewProjectDialog::projectName() const
{
    return m_name->text().trimmed();
}

QString NewProjectDialog::location() const
{
    return m_location->text().trimmed();
}

cv_ffi::project::PlatformMask NewProjectDialog::platforms() const
{
    cv_ffi::project::PlatformMask mask = 0;
    for (std::size_t index = 0; index < kPlatforms.size(); ++index) {
        if (m_platformBoxes.at(static_cast<qsizetype>(index))->isChecked()) {
            mask |= cv_ffi::project::ToMask(kPlatforms[index].platform);
        }
    }
    return mask;
}

QString NewProjectDialog::targetFolder() const
{
    if (projectName().isEmpty() || location().isEmpty()) {
        return {};
    }
    return QDir::cleanPath(QDir(location()).filePath(projectName()));
}

bool NewProjectDialog::isInputValid() const
{
    bool complete = true;
    return textProblem(&complete).isEmpty() && complete && folderProblem().isEmpty();
}

QString NewProjectDialog::errorText() const
{
    return m_error->text();
}

// -- checking ---------------------------------------------------------------------------------------------

QString NewProjectDialog::textProblem(bool* complete) const
{
    *complete = true;
    const QString name = projectName();
    if (name.isEmpty()) {
        *complete = false;
        return {};
    }
    if (std::ranges::any_of(name, [](const QChar character) {
            return kIllegalNameCharacters.contains(character) || character.unicode() < 0x20;
        })) {
        return tr("The name cannot contain any of these characters: %1").arg(kIllegalNameCharacters);
    }
    if (name.endsWith(QLatin1Char('.')) || name.endsWith(QLatin1Char(' ')) || name == QLatin1String(".") ||
        name == QLatin1String("..")) {
        return tr("The name cannot end with a dot or a space.");
    }
    if (location().isEmpty()) {
        *complete = false;
        return {};
    }
    const QString version = m_engineVersion->text().trimmed();
    static const QRegularExpression versionPattern(QStringLiteral("^[0-9]+\\.[0-9]+\\.[0-9]+$"));
    if (!version.isEmpty() && !versionPattern.match(version).hasMatch()) {
        return tr("The engine version must look like 1.2.3.");
    }
    return {};
}

QString NewProjectDialog::folderProblem() const
{
    const QString target = targetFolder();
    if (target.isEmpty()) {
        return {};
    }
    const QFileInfo info(target);
    if (!info.exists()) {
        return {};
    }
    if (!info.isDir()) {
        return tr("%1 is a file.").arg(QDir::toNativeSeparators(target));
    }
    if (!QDir(target).isEmpty(QDir::AllEntries | QDir::NoDotAndDotDot | QDir::Hidden | QDir::System)) {
        return tr("The folder %1 already exists and is not empty.").arg(QDir::toNativeSeparators(target));
    }
    return {};
}

void NewProjectDialog::updateState()
{
    // Editing the input makes the last failure stale.
    m_createError.clear();

    bool complete = true;
    QString problem = textProblem(&complete);
    if (problem.isEmpty()) {
        problem = folderProblem();
    }
    m_error->setText(problem);

    const QString target = targetFolder();
    m_preview->setText(
        target.isEmpty() ? QString() : tr("The project will be created in %1").arg(QDir::toNativeSeparators(target))
    );
    m_buttons->button(QDialogButtonBox::Ok)->setEnabled(complete && problem.isEmpty());
}

cv_ffi::project::CreateOptions NewProjectDialog::options() const
{
    cv_ffi::project::CreateOptions result;
    result.name = projectName().toStdString();
    result.description = m_description->text().trimmed().toStdString();
    if (const QString author = m_author->text().trimmed(); !author.isEmpty()) {
        result.author = author.toStdString();
    }
    if (const QString version = m_engineVersion->text().trimmed(); !version.isEmpty()) {
        result.engineVersion = version.toStdString();
    }
    result.platforms = platforms();
    return result;
}

// -- actions ----------------------------------------------------------------------------------------------

void NewProjectDialog::browseForLocation()
{
    const QString start = QDir(location()).exists() ? location() : QDir::homePath();
    const QString chosen =
        QFileDialog::getExistingDirectory(this, tr("Choose the folder to create the project in"), start);
    if (!chosen.isEmpty()) {
        m_location->setText(chosen);
    }
}

void NewProjectDialog::accept()
{
    // The text must be fine; whether the folder is free is the project system's call (it may have changed since the
    // input was last checked), and its answer is shown here.
    bool complete = true;
    if (!textProblem(&complete).isEmpty() || !complete) {
        return;
    }
    const auto created = m_service.create(location(), options());
    if (!created) {
        m_createError = ErrorText(created.error());
        m_error->setText(m_createError);
        return;
    }
    QDialog::accept();
}

} // namespace editor
