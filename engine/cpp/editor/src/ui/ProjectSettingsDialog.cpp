#include "ui/ProjectSettingsDialog.hpp"

#include <QAbstractButton>
#include <QComboBox>
#include <QDialogButtonBox>
#include <QFormLayout>
#include <QGroupBox>
#include <QHBoxLayout>
#include <QLabel>
#include <QLineEdit>
#include <QListWidget>
#include <QMessageBox>
#include <QPlainTextEdit>
#include <QPushButton>
#include <QRegularExpression>
#include <QVBoxLayout>
#include <algorithm>
#include <array>

#include <QTabWidget>

#include "project/ProjectService.hpp"

namespace editor {

namespace {

namespace project = cv_ffi::project;
using project::Platform;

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

constexpr std::array<const char*, 3> kOptimizations{"Debug", "Release", "Dist"};

// QStringLiteral does not allocate
// NOLINTNEXTLINE(bugprone-throwing-static-initialization)
const QString kErrorStyle = QStringLiteral("border: 1px solid #c0392b;");

QString PlatformLabel(int number)
{
    // Not "auto*": a std::array iterator is a pointer in libstdc++, but a class type in MSVC's STL.
    //
    // NOLINTNEXTLINE(readability-qualified-auto)
    if (const auto it = std::ranges::find_if(
            kPlatforms, [&](const auto& entry) { return static_cast<int>(entry.platform) == number; }
        );
        it != std::ranges::end(kPlatforms)) {
        return QString::fromLatin1(it->label);
    }
    return {};
}

void FillPlatformCombo(QComboBox* combo, const QString& noneText)
{
    combo->addItem(noneText, -1);
    for (const PlatformEntry& entry : kPlatforms) {
        combo->addItem(QString::fromLatin1(entry.label), static_cast<int>(entry.platform));
    }
}

int ComboPlatform(const QComboBox* combo)
{
    return combo->currentData().toInt();
}

void SetComboPlatform(QComboBox* combo, int number)
{
    const int index = combo->findData(number);
    combo->setCurrentIndex(index >= 0 ? index : 0);
}

QString TabKey(ProjectSettingsDialog::Tab tab)
{
    switch (tab) {
        case ProjectSettingsDialog::Tab::General:
            return QStringLiteral("general");
        case ProjectSettingsDialog::Tab::Project:
            return QStringLiteral("project");
        case ProjectSettingsDialog::Tab::User:
            return QStringLiteral("user");
        case ProjectSettingsDialog::Tab::Effective:
            return QStringLiteral("effective");
        case ProjectSettingsDialog::Tab::Build:
            return QStringLiteral("build");
    }
    return {};
}

QString TabTitle(ProjectSettingsDialog::Tab tab)
{
    switch (tab) {
        case ProjectSettingsDialog::Tab::General:
            return QObject::tr("General");
        case ProjectSettingsDialog::Tab::Project:
            return QObject::tr("Project");
        case ProjectSettingsDialog::Tab::User:
            return QObject::tr("My settings");
        case ProjectSettingsDialog::Tab::Effective:
            return QObject::tr("Effective");
        case ProjectSettingsDialog::Tab::Build:
            return QObject::tr("Build");
    }
    return {};
}

/// The fields of each tab, as the project system names them in `invalid project <field>: <reason>`.
QStringList FieldsOf(ProjectSettingsDialog::Tab tab)
{
    switch (tab) {
        case ProjectSettingsDialog::Tab::General:
            return {QStringLiteral("description"), QStringLiteral("author")};
        case ProjectSettingsDialog::Tab::Project:
            return {QStringLiteral("startup_scene"), QStringLiteral("default_platform"), QStringLiteral("packages")};
        case ProjectSettingsDialog::Tab::User:
            return {QStringLiteral("startup_scene"), QStringLiteral("default_platform")};
        case ProjectSettingsDialog::Tab::Build:
            return {QStringLiteral("target_triple"), QStringLiteral("output_dir"), QStringLiteral("output_name")};
        case ProjectSettingsDialog::Tab::Effective:
            break;
    }
    return {};
}

QLabel* MakeErrorLabel(QWidget* parent)
{
    auto* label = new QLabel(parent);
    label->setWordWrap(true);
    label->setTextInteractionFlags(Qt::TextSelectableByMouse);
    label->setStyleSheet(QStringLiteral("color: #c0392b;"));
    return label;
}

} // namespace

ProjectSettingsDialog::ProjectSettingsDialog(ProjectService& service, QWidget* parent)
    : QDialog(parent), m_service(service)
{
    if (const auto& info = m_service.info(); info) {
        m_projectId = QString::fromStdString(info->id);
        m_projectName = QString::fromStdString(info->name);
    }
    setWindowTitle(tr("Project Settings - %1").arg(m_projectName));
    resize(560, 460);

    m_tabs = new QTabWidget(this);

    // -- General --------------------------------------------------------------------------------------------
    {
        auto* page = new QWidget(this);
        m_nameLabel = new QLabel(m_projectName, page);
        m_nameLabel->setTextInteractionFlags(Qt::TextSelectableByMouse);
        m_nameLabel->setToolTip(
            tr("The name is the name of the project's folder and file; it cannot be changed here.")
        );
        m_description = new QLineEdit(page);
        m_author = new QLineEdit(page);
        auto* form = new QFormLayout;
        form->addRow(tr("Name:"), m_nameLabel);
        form->addRow(tr("Description:"), m_description);
        form->addRow(tr("Author:"), m_author);
        auto* layout = new QVBoxLayout(page);
        layout->addLayout(form);
        m_errorLabels[static_cast<int>(Tab::General)] = MakeErrorLabel(page);
        layout->addWidget(m_errorLabels[static_cast<int>(Tab::General)]);
        layout->addStretch(1);
        m_tabs->addTab(page, TabTitle(Tab::General));
    }

    // -- Project ----------------------------------------------------------------------------------------------
    {
        auto* page = new QWidget(this);
        m_projectScene = new QLineEdit(page);
        m_projectScene->setPlaceholderText(tr("none - a path inside Assets, like Scenes/Main.scene"));
        m_projectPlatform = new QComboBox(page);
        FillPlatformCombo(m_projectPlatform, tr("(none)"));
        m_packages = new QListWidget(page);
        m_packages->setSelectionMode(QAbstractItemView::SingleSelection);
        auto* addButton = new QPushButton(tr("Add"), page);
        auto* removeButton = new QPushButton(tr("Remove"), page);
        addButton->setAutoDefault(false);
        removeButton->setAutoDefault(false);
        auto* packageButtons = new QVBoxLayout;
        packageButtons->addWidget(addButton);
        packageButtons->addWidget(removeButton);
        packageButtons->addStretch(1);
        auto* packageRow = new QHBoxLayout;
        packageRow->addWidget(m_packages, 1);
        packageRow->addLayout(packageButtons);
        auto* hint = new QLabel(tr("Shared by everyone who works on the project (Config/Project.json)."), page);
        hint->setWordWrap(true);
        auto* form = new QFormLayout;
        form->addRow(tr("Startup scene:"), m_projectScene);
        form->addRow(tr("Default platform:"), m_projectPlatform);
        form->addRow(tr("Packages:"), packageRow);
        auto* layout = new QVBoxLayout(page);
        layout->addWidget(hint);
        layout->addLayout(form);
        m_errorLabels[static_cast<int>(Tab::Project)] = MakeErrorLabel(page);
        layout->addWidget(m_errorLabels[static_cast<int>(Tab::Project)]);
        m_tabs->addTab(page, TabTitle(Tab::Project));
        connect(addButton, &QPushButton::clicked, this, &ProjectSettingsDialog::addPackage);
        connect(removeButton, &QPushButton::clicked, this, &ProjectSettingsDialog::removePackage);
    }

    // -- My settings ------------------------------------------------------------------------------------------
    {
        auto* page = new QWidget(this);
        m_userScene = new QLineEdit(page);
        m_userScene->setPlaceholderText(tr("use the project's"));
        m_userPlatform = new QComboBox(page);
        FillPlatformCombo(m_userPlatform, tr("(use the project's)"));
        auto* hint = new QLabel(
            tr("Your own values; they win over the project's and are kept out of version control (Config/User.json)."),
            page
        );
        hint->setWordWrap(true);
        auto* form = new QFormLayout;
        form->addRow(tr("Startup scene:"), m_userScene);
        form->addRow(tr("Default platform:"), m_userPlatform);
        auto* layout = new QVBoxLayout(page);
        layout->addWidget(hint);
        layout->addLayout(form);
        m_errorLabels[static_cast<int>(Tab::User)] = MakeErrorLabel(page);
        layout->addWidget(m_errorLabels[static_cast<int>(Tab::User)]);
        layout->addStretch(1);
        m_tabs->addTab(page, TabTitle(Tab::User));
    }

    // -- Effective -------------------------------------------------------------------------------------------
    {
        auto* page = new QWidget(this);
        auto* hint = new QLabel(
            tr("What the editor uses: your values on top of the project's. Change them in the other tabs."), page
        );
        hint->setWordWrap(true);
        m_effective = new QPlainTextEdit(page);
        m_effective->setReadOnly(true);
        auto* layout = new QVBoxLayout(page);
        layout->addWidget(hint);
        layout->addWidget(m_effective, 1);
        m_tabs->addTab(page, TabTitle(Tab::Effective));
    }

    // -- Build -----------------------------------------------------------------------------------------------
    {
        auto* page = new QWidget(this);
        m_buildPlatform = new QComboBox(page);
        m_buildOptimization = new QComboBox(page);
        for (const char* name : kOptimizations) {
            m_buildOptimization->addItem(QString::fromLatin1(name));
        }
        m_buildTriple = new QLineEdit(page);
        m_buildDir = new QLineEdit(page);
        m_buildDir->setPlaceholderText(tr("relative to Build/<Platform>, like dist"));
        m_buildName = new QLineEdit(page);
        m_buildName->setPlaceholderText(tr("the project's name"));
        m_buildNone = new QLabel(tr("This project has no build configuration yet."), page);
        auto* form = new QFormLayout;
        form->addRow(tr("Platform:"), m_buildPlatform);
        form->addRow(tr("Optimization:"), m_buildOptimization);
        form->addRow(tr("Target triple:"), m_buildTriple);
        form->addRow(tr("Output folder:"), m_buildDir);
        form->addRow(tr("Output name:"), m_buildName);
        auto* layout = new QVBoxLayout(page);
        layout->addWidget(m_buildNone);
        layout->addLayout(form);
        m_errorLabels[static_cast<int>(Tab::Build)] = MakeErrorLabel(page);
        layout->addWidget(m_errorLabels[static_cast<int>(Tab::Build)]);
        layout->addStretch(1);
        m_tabs->addTab(page, TabTitle(Tab::Build));
    }

    m_status = new QLabel(this);
    m_status->setWordWrap(true);
    m_buttons = new QDialogButtonBox(QDialogButtonBox::Save | QDialogButtonBox::Reset | QDialogButtonBox::Close, this);
    m_buttons->button(QDialogButtonBox::Reset)->setText(tr("Revert"));
    m_buttons->button(QDialogButtonBox::Save)->setDefault(true);

    auto* layout = new QVBoxLayout(this);
    layout->addWidget(m_tabs, 1);
    layout->addWidget(m_status);
    layout->addWidget(m_buttons);

    connect(m_buttons, &QDialogButtonBox::clicked, this, [this](QAbstractButton* button) {
        switch (m_buttons->standardButton(button)) {
            case QDialogButtonBox::Save:
                save();
                break;
            case QDialogButtonBox::Reset:
                revert();
                break;
            default:
                break;
        }
    });
    connect(m_buttons, &QDialogButtonBox::rejected, this, &ProjectSettingsDialog::reject);

    // Edits.
    connect(m_description, &QLineEdit::textChanged, this, [this] { onEdited(Tab::General); });
    connect(m_author, &QLineEdit::textChanged, this, [this] { onEdited(Tab::General); });
    connect(m_projectScene, &QLineEdit::textChanged, this, [this] { onEdited(Tab::Project); });
    connect(m_projectPlatform, &QComboBox::currentIndexChanged, this, [this] { onEdited(Tab::Project); });
    connect(m_packages, &QListWidget::itemChanged, this, [this] { onEdited(Tab::Project); });
    connect(m_userScene, &QLineEdit::textChanged, this, [this] { onEdited(Tab::User); });
    connect(m_userPlatform, &QComboBox::currentIndexChanged, this, [this] { onEdited(Tab::User); });
    connect(m_buildOptimization, &QComboBox::currentIndexChanged, this, [this] { onEdited(Tab::Build); });
    connect(m_buildTriple, &QLineEdit::textChanged, this, [this] { onEdited(Tab::Build); });
    connect(m_buildDir, &QLineEdit::textChanged, this, [this] { onEdited(Tab::Build); });
    connect(m_buildName, &QLineEdit::textChanged, this, [this] { onEdited(Tab::Build); });
    connect(m_buildPlatform, &QComboBox::currentIndexChanged, this, &ProjectSettingsDialog::onBuildPlatformChanged);

    // What changes the effective settings from outside this dialog.
    connect(&m_service, &ProjectService::settingsSaved, this, &ProjectSettingsDialog::onProjectEvent);
    connect(&m_service, &ProjectService::userSettingsSaved, this, &ProjectSettingsDialog::onProjectEvent);

    loadAll();
}

// -- reading and writing the widgets ---------------------------------------------------------------------------

ProjectSettingsDialog::GeneralState ProjectSettingsDialog::readGeneral() const
{
    return {.description = m_description->text().trimmed(), .author = m_author->text().trimmed()};
}

void ProjectSettingsDialog::writeGeneral(const GeneralState& state)
{
    m_description->setText(state.description);
    m_author->setText(state.author);
}

ProjectSettingsDialog::SettingsState ProjectSettingsDialog::readProjectSettings() const
{
    SettingsState state;
    state.scene = m_projectScene->text().trimmed();
    state.platform = ComboPlatform(m_projectPlatform);
    state.packages = projectPackages();
    return state;
}

void ProjectSettingsDialog::writeProjectSettings(const SettingsState& state)
{
    m_projectScene->setText(state.scene);
    SetComboPlatform(m_projectPlatform, state.platform);
    m_packages->clear();
    for (const QString& package : state.packages) {
        auto* item = new QListWidgetItem(package, m_packages);
        item->setFlags(item->flags() | Qt::ItemIsEditable);
    }
}

ProjectSettingsDialog::SettingsState ProjectSettingsDialog::readUserSettings() const
{
    SettingsState state;
    state.scene = m_userScene->text().trimmed();
    state.platform = ComboPlatform(m_userPlatform);
    return state;
}

void ProjectSettingsDialog::writeUserSettings(const SettingsState& state)
{
    m_userScene->setText(state.scene);
    SetComboPlatform(m_userPlatform, state.platform);
}

ProjectSettingsDialog::BuildState ProjectSettingsDialog::readBuild() const
{
    return {
        .optimization = m_buildOptimization->currentIndex(),
        .triple = m_buildTriple->text().trimmed(),
        .dir = m_buildDir->text().trimmed(),
        .name = m_buildName->text().trimmed(),
    };
}

void ProjectSettingsDialog::writeBuild(const BuildState& state)
{
    m_buildOptimization->setCurrentIndex(state.optimization);
    m_buildTriple->setText(state.triple);
    m_buildDir->setText(state.dir);
    m_buildName->setText(state.name);
}

void ProjectSettingsDialog::stashBuildEdit()
{
    if (m_shownBuildPlatform >= 0) {
        m_editedBuild[m_shownBuildPlatform] = readBuild();
    }
}

// -- public setters and getters ---------------------------------------------------------------------------

void ProjectSettingsDialog::setDescription(const QString& text)
{
    m_description->setText(text);
}

void ProjectSettingsDialog::setAuthor(const QString& text)
{
    m_author->setText(text);
}

QString ProjectSettingsDialog::description() const
{
    return m_description->text();
}

QString ProjectSettingsDialog::author() const
{
    return m_author->text();
}

QString ProjectSettingsDialog::projectName() const
{
    return m_projectName;
}

void ProjectSettingsDialog::setProjectStartupScene(const QString& scene)
{
    m_projectScene->setText(scene);
}

void ProjectSettingsDialog::setProjectDefaultPlatform(std::optional<Platform> platform)
{
    SetComboPlatform(m_projectPlatform, platform ? static_cast<int>(*platform) : -1);
}

void ProjectSettingsDialog::setProjectPackages(const QStringList& packages)
{
    SettingsState state = readProjectSettings();
    state.packages = packages;
    writeProjectSettings(state);
}

QString ProjectSettingsDialog::projectStartupScene() const
{
    return m_projectScene->text();
}

std::optional<Platform> ProjectSettingsDialog::projectDefaultPlatform() const
{
    const int number = ComboPlatform(m_projectPlatform);
    return number < 0 ? std::nullopt : std::optional<Platform>(static_cast<Platform>(number));
}

QStringList ProjectSettingsDialog::projectPackages() const
{
    QStringList packages;
    for (int row = 0; row < m_packages->count(); ++row) {
        const QString text = m_packages->item(row)->text().trimmed();
        if (!text.isEmpty()) {
            packages << text;
        }
    }
    return packages;
}

void ProjectSettingsDialog::setUserStartupScene(const QString& scene)
{
    m_userScene->setText(scene);
}

void ProjectSettingsDialog::setUserDefaultPlatform(std::optional<Platform> platform)
{
    SetComboPlatform(m_userPlatform, platform ? static_cast<int>(*platform) : -1);
}

QString ProjectSettingsDialog::userStartupScene() const
{
    return m_userScene->text();
}

std::optional<Platform> ProjectSettingsDialog::userDefaultPlatform() const
{
    const int number = ComboPlatform(m_userPlatform);
    return number < 0 ? std::nullopt : std::optional<Platform>(static_cast<Platform>(number));
}

QString ProjectSettingsDialog::effectiveText() const
{
    return m_effective->toPlainText();
}

QList<Platform> ProjectSettingsDialog::buildPlatforms() const
{
    QList<Platform> platforms;
    for (int index = 0; index < m_buildPlatform->count(); ++index) {
        platforms << static_cast<Platform>(m_buildPlatform->itemData(index).toInt());
    }
    return platforms;
}

bool ProjectSettingsDialog::selectBuildPlatform(Platform platform)
{
    const int index = m_buildPlatform->findData(static_cast<int>(platform));
    if (index < 0) {
        return false;
    }
    m_buildPlatform->setCurrentIndex(index);
    return true;
}

std::optional<Platform> ProjectSettingsDialog::currentBuildPlatform() const
{
    return m_shownBuildPlatform < 0 ? std::nullopt
                                    : std::optional<Platform>(static_cast<Platform>(m_shownBuildPlatform));
}

void ProjectSettingsDialog::setBuildOptimization(project::Optimization optimization)
{
    m_buildOptimization->setCurrentIndex(static_cast<int>(optimization));
}

void ProjectSettingsDialog::setBuildTargetTriple(const QString& triple)
{
    m_buildTriple->setText(triple);
}

void ProjectSettingsDialog::setBuildOutputDir(const QString& dir)
{
    m_buildDir->setText(dir);
}

void ProjectSettingsDialog::setBuildOutputName(const QString& name)
{
    m_buildName->setText(name);
}

project::Optimization ProjectSettingsDialog::buildOptimization() const
{
    return static_cast<project::Optimization>(m_buildOptimization->currentIndex());
}

QString ProjectSettingsDialog::buildTargetTriple() const
{
    return m_buildTriple->text();
}

QString ProjectSettingsDialog::buildOutputDir() const
{
    return m_buildDir->text();
}

QString ProjectSettingsDialog::buildOutputName() const
{
    return m_buildName->text();
}

void ProjectSettingsDialog::setCurrentTab(Tab tab)
{
    m_tabs->setCurrentIndex(static_cast<int>(tab));
}

ProjectSettingsDialog::Tab ProjectSettingsDialog::currentTab() const
{
    return static_cast<Tab>(m_tabs->currentIndex());
}

// -- the package list --------------------------------------------------------------------------------------

void ProjectSettingsDialog::addPackage()
{
    auto* item = new QListWidgetItem(tr("new-package"), m_packages);
    item->setFlags(item->flags() | Qt::ItemIsEditable);
    m_packages->setCurrentItem(item);
    m_packages->editItem(item);
}

void ProjectSettingsDialog::removePackage()
{
    delete m_packages->takeItem(m_packages->currentRow());
    onEdited(Tab::Project);
}

// -- loading -----------------------------------------------------------------------------------------------

void ProjectSettingsDialog::loadAll()
{
    m_loading = true;
    for (const Tab tab : {Tab::General, Tab::Project, Tab::User, Tab::Build}) {
        clearErrors(tab);
    }

    if (const auto& info = m_service.info(); info) {
        m_loadedGeneral = {
            .description = QString::fromStdString(info->description),
            .author = info->author ? QString::fromStdString(*info->author) : QString(),
        };
    }
    writeGeneral(m_loadedGeneral);

    const auto fill = [this](project::SettingsKind kind, SettingsState& loaded, Tab tab) {
        const auto settings = m_service.loadSettings(kind);
        if (!settings) {
            showError(tab, settings.error());
            return;
        }
        loaded.scene = settings->startupScene ? QString::fromStdString(*settings->startupScene) : QString();
        loaded.platform = settings->defaultPlatform ? static_cast<int>(*settings->defaultPlatform) : -1;
        loaded.packages.clear();
        for (const std::string& package : settings->packages) {
            loaded.packages << QString::fromStdString(package);
        }
    };
    fill(project::SettingsKind::Project, m_loadedProject, Tab::Project);
    writeProjectSettings(m_loadedProject);
    fill(project::SettingsKind::User, m_loadedUser, Tab::User);
    writeUserSettings(m_loadedUser);

    if (!loadBuildConfigs()) {
        // the reason is shown under the Build tab
    }
    loadEffective();
    m_loading = false;
    refreshDirtyMarks();
}

bool ProjectSettingsDialog::loadBuildConfigs()
{
    m_loadedBuild.clear();
    m_editedBuild.clear();
    m_shownBuildPlatform = -1;
    m_buildPlatform->blockSignals(true);
    m_buildPlatform->clear();

    bool ok = true;
    const auto mask = m_service.buildPlatforms();
    if (!mask) {
        showError(Tab::Build, mask.error());
        ok = false;
    } else {
        for (const PlatformEntry& entry : kPlatforms) {
            if (!project::Contains(*mask, entry.platform)) {
                continue;
            }
            const auto config = m_service.loadBuildConfig(entry.platform);
            if (!config) {
                showError(Tab::Build, config.error());
                ok = false;
                continue;
            }
            BuildState state;
            state.optimization = static_cast<int>(config->optimization);
            state.triple = QString::fromStdString(config->targetTriple);
            state.dir = QString::fromStdString(config->outputDir);
            state.name = config->outputName ? QString::fromStdString(*config->outputName) : QString();
            m_loadedBuild[static_cast<int>(entry.platform)] = state;
            m_buildPlatform->addItem(QString::fromLatin1(entry.label), static_cast<int>(entry.platform));
        }
    }
    m_buildPlatform->blockSignals(false);

    const bool any = m_buildPlatform->count() > 0;
    m_buildNone->setVisible(!any);
    for (QWidget* widget : {
             static_cast<QWidget*>(m_buildPlatform),
             static_cast<QWidget*>(m_buildOptimization),
             static_cast<QWidget*>(m_buildTriple),
             static_cast<QWidget*>(m_buildDir),
             static_cast<QWidget*>(m_buildName),
         }) {
        widget->setEnabled(any);
    }
    if (any) {
        m_buildPlatform->setCurrentIndex(0);
        m_shownBuildPlatform = m_buildPlatform->currentData().toInt();
        writeBuild(m_loadedBuild.value(m_shownBuildPlatform));
    } else {
        writeBuild(BuildState{});
    }
    return ok;
}

void ProjectSettingsDialog::loadEffective()
{
    const auto effective = m_service.loadSettings(project::SettingsKind::Effective);
    if (!effective) {
        m_effective->setPlainText(ErrorText(effective.error()));
        return;
    }
    const QString none = tr("(none)");
    QStringList packages;
    for (const std::string& package : effective->packages) {
        packages << QString::fromStdString(package);
    }
    const QString platform =
        effective->defaultPlatform ? PlatformLabel(static_cast<int>(*effective->defaultPlatform)) : none;
    m_effective->setPlainText(tr("Startup scene: %1\nDefault platform: %2\nPackages: %3")
                                  .arg(
                                      effective->startupScene ? QString::fromStdString(*effective->startupScene) : none,
                                      platform,
                                      packages.isEmpty() ? none : packages.join(QStringLiteral(", "))
                                  ));
}

void ProjectSettingsDialog::onProjectEvent(const QString& projectId)
{
    if (projectId == m_projectId) {
        loadEffective();
    }
}

void ProjectSettingsDialog::onBuildPlatformChanged(int index)
{
    if (m_loading) {
        return;
    }
    stashBuildEdit();
    clearErrors(Tab::Build);
    if (index < 0) {
        return;
    }
    m_loading = true;
    m_shownBuildPlatform = m_buildPlatform->itemData(index).toInt();
    writeBuild(m_editedBuild.value(m_shownBuildPlatform, m_loadedBuild.value(m_shownBuildPlatform)));
    m_loading = false;
    refreshDirtyMarks();
}

// -- dirty -------------------------------------------------------------------------------------------------

QList<ProjectSettingsDialog::Tab> ProjectSettingsDialog::dirtyTabs() const
{
    QList<Tab> tabs;
    if (readGeneral() != m_loadedGeneral) {
        tabs << Tab::General;
    }
    if (readProjectSettings() != m_loadedProject) {
        tabs << Tab::Project;
    }
    if (readUserSettings() != m_loadedUser) {
        tabs << Tab::User;
    }
    for (auto it = m_loadedBuild.cbegin(); it != m_loadedBuild.cend(); ++it) {
        const BuildState current =
            it.key() == m_shownBuildPlatform ? readBuild() : m_editedBuild.value(it.key(), it.value());
        if (current != it.value()) {
            tabs << Tab::Build;
            break;
        }
    }
    return tabs;
}

bool ProjectSettingsDialog::isDirty() const
{
    return !dirtyTabs().isEmpty();
}

void ProjectSettingsDialog::refreshDirtyMarks()
{
    const QList<Tab> dirty = dirtyTabs();
    for (const Tab tab : {Tab::General, Tab::Project, Tab::User, Tab::Effective, Tab::Build}) {
        const QString mark = dirty.contains(tab) ? QStringLiteral(" *") : QString();
        m_tabs->setTabText(static_cast<int>(tab), TabTitle(tab) + mark);
    }
    m_buttons->button(QDialogButtonBox::Save)->setEnabled(!dirty.isEmpty());
    m_buttons->button(QDialogButtonBox::Reset)->setEnabled(!dirty.isEmpty());
}

void ProjectSettingsDialog::onEdited(Tab tab)
{
    if (m_loading) {
        return;
    }
    clearErrors(tab);
    refreshDirtyMarks();
}

// -- errors ------------------------------------------------------------------------------------------------

QWidget* ProjectSettingsDialog::fieldWidget(Tab tab, const QString& field) const
{
    switch (tab) {
        case Tab::General:
            if (field == QLatin1String("description")) {
                return m_description;
            }
            if (field == QLatin1String("author")) {
                return m_author;
            }
            break;
        case Tab::Project:
            if (field == QLatin1String("startup_scene")) {
                return m_projectScene;
            }
            if (field == QLatin1String("default_platform")) {
                return m_projectPlatform;
            }
            if (field == QLatin1String("packages")) {
                return m_packages;
            }
            break;
        case Tab::User:
            if (field == QLatin1String("startup_scene")) {
                return m_userScene;
            }
            if (field == QLatin1String("default_platform")) {
                return m_userPlatform;
            }
            break;
        case Tab::Build:
            if (field == QLatin1String("target_triple")) {
                return m_buildTriple;
            }
            if (field == QLatin1String("output_dir")) {
                return m_buildDir;
            }
            if (field == QLatin1String("output_name")) {
                return m_buildName;
            }
            break;
        case Tab::Effective:
            break;
    }
    return nullptr;
}

void ProjectSettingsDialog::clearErrors(Tab tab)
{
    m_tabErrors.remove(static_cast<int>(tab));
    if (QLabel* label = m_errorLabels.value(static_cast<int>(tab), nullptr); label != nullptr) {
        label->clear();
    }
    for (const QString& field : FieldsOf(tab)) {
        m_fieldErrors.remove(TabKey(tab) + QLatin1Char('/') + field);
        if (QWidget* widget = fieldWidget(tab, field); widget != nullptr) {
            widget->setStyleSheet(QString());
            widget->setToolTip(QString());
        }
    }
}

void ProjectSettingsDialog::showError(Tab tab, const project::Error& error)
{
    const QString text = ErrorText(error);
    m_tabErrors[static_cast<int>(tab)] = text;
    if (QLabel* label = m_errorLabels.value(static_cast<int>(tab), nullptr); label != nullptr) {
        label->setText(text);
    }
    if (error.kind != project::ErrorKind::InvalidField) {
        return;
    }
    // "invalid project <field>: <reason>" - the field is the one the project system names in the file.
    static const QRegularExpression pattern(
        QStringLiteral("invalid project ([A-Za-z_]+): (.*)$"), QRegularExpression::DotMatchesEverythingOption
    );
    const QRegularExpressionMatch match = pattern.match(QString::fromStdString(error.message));
    if (!match.hasMatch()) {
        return;
    }
    const QString field = match.captured(1);
    const QString reason = match.captured(2);
    m_fieldErrors[TabKey(tab) + QLatin1Char('/') + field] = reason;
    if (QWidget* widget = fieldWidget(tab, field); widget != nullptr) {
        widget->setStyleSheet(kErrorStyle);
        widget->setToolTip(reason);
    }
}

QString ProjectSettingsDialog::tabError(Tab tab) const
{
    return m_tabErrors.value(static_cast<int>(tab));
}

QString ProjectSettingsDialog::fieldError(Tab tab, const QString& field) const
{
    return m_fieldErrors.value(TabKey(tab) + QLatin1Char('/') + field);
}

QString ProjectSettingsDialog::statusText() const
{
    return m_status->text();
}

void ProjectSettingsDialog::setStatus(const QString& text, bool isError)
{
    m_status->setText(text);
    m_status->setStyleSheet(isError ? QStringLiteral("color: #c0392b;") : QString());
}

// -- saving ------------------------------------------------------------------------------------------------

bool ProjectSettingsDialog::saveGeneral()
{
    clearErrors(Tab::General);
    const GeneralState state = readGeneral();
    // An empty author removes it; the description is always written (an empty one is a valid description).
    const auto saved = m_service.saveManifest(state.description, state.author);
    if (!saved) {
        showError(Tab::General, saved.error());
        return false;
    }
    m_loadedGeneral = state;
    return true;
}

bool ProjectSettingsDialog::saveSettings(project::SettingsKind kind)
{
    const Tab tab = kind == project::SettingsKind::Project ? Tab::Project : Tab::User;
    clearErrors(tab);
    const SettingsState state = kind == project::SettingsKind::Project ? readProjectSettings() : readUserSettings();

    project::Settings settings;
    if (!state.scene.isEmpty()) {
        settings.startupScene = state.scene.toStdString();
    }
    if (state.platform >= 0) {
        settings.defaultPlatform = static_cast<Platform>(state.platform);
    }
    for (const QString& package : state.packages) {
        settings.packages.push_back(package.toStdString());
    }
    const auto saved = m_service.saveSettings(kind, settings);
    if (!saved) {
        showError(tab, saved.error());
        return false;
    }
    (kind == project::SettingsKind::Project ? m_loadedProject : m_loadedUser) = state;
    // The list shows what was saved (empty entries gone).
    m_loading = true;
    if (kind == project::SettingsKind::Project) {
        writeProjectSettings(state);
    }
    m_loading = false;
    return true;
}

bool ProjectSettingsDialog::saveBuild()
{
    clearErrors(Tab::Build);
    stashBuildEdit();
    for (auto it = m_loadedBuild.begin(); it != m_loadedBuild.end(); ++it) {
        const BuildState state = m_editedBuild.value(it.key(), it.value());
        if (state == it.value()) {
            continue;
        }
        project::BuildConfig config;
        config.platform = static_cast<Platform>(it.key());
        config.optimization = static_cast<project::Optimization>(state.optimization);
        config.targetTriple = state.triple.toStdString();
        config.outputDir = state.dir.toStdString();
        if (!state.name.isEmpty()) {
            config.outputName = state.name.toStdString();
        }
        const auto saved = m_service.saveBuildConfig(config);
        if (!saved) {
            // Show the platform the error is about, so the marked field is the one that is wrong.
            if (m_shownBuildPlatform != it.key()) {
                selectBuildPlatform(config.platform);
            }
            showError(Tab::Build, saved.error());
            return false;
        }
        it.value() = state;
        m_editedBuild[it.key()] = state;
    }
    return true;
}

bool ProjectSettingsDialog::save()
{
    const QList<Tab> dirty = dirtyTabs();
    if (dirty.isEmpty()) {
        setStatus(tr("Nothing to save."), false);
        return true;
    }
    QStringList saved;
    QStringList failed;
    std::optional<Tab> firstFailed;
    const auto attempt = [&](Tab tab, bool ok) {
        (ok ? saved : failed) << TabTitle(tab);
        if (!ok && !firstFailed) {
            firstFailed = tab;
        }
    };
    if (dirty.contains(Tab::General)) {
        attempt(Tab::General, saveGeneral());
    }
    if (dirty.contains(Tab::Project)) {
        attempt(Tab::Project, saveSettings(project::SettingsKind::Project));
    }
    if (dirty.contains(Tab::User)) {
        attempt(Tab::User, saveSettings(project::SettingsKind::User));
    }
    if (dirty.contains(Tab::Build)) {
        attempt(Tab::Build, saveBuild());
    }

    loadEffective();
    refreshDirtyMarks();
    if (failed.isEmpty()) {
        setStatus(tr("Saved: %1.").arg(saved.join(QStringLiteral(", "))), false);
        return true;
    }
    QString text = tr("Not saved: %1 (see the message under the tab).").arg(failed.join(QStringLiteral(", ")));
    if (!saved.isEmpty()) {
        text += QLatin1Char(' ') + tr("Saved: %1.").arg(saved.join(QStringLiteral(", ")));
    }
    setStatus(text, true);
    if (firstFailed) {
        setCurrentTab(*firstFailed);
    }
    return false;
}

void ProjectSettingsDialog::revert()
{
    loadAll();
    setStatus(tr("Back to what is in the project's files."), false);
}

void ProjectSettingsDialog::reject()
{
    if (m_confirmDiscard && isDirty()) {
        const auto answer = QMessageBox::question(
            this,
            tr("Unsaved changes"),
            tr("Save the changes to the project settings before closing?"),
            QMessageBox::Save | QMessageBox::Discard | QMessageBox::Cancel,
            QMessageBox::Save
        );
        if (answer == QMessageBox::Cancel) {
            return;
        }
        if (answer == QMessageBox::Save && !save()) {
            return;
        }
    }
    QDialog::reject();
}

} // namespace editor
