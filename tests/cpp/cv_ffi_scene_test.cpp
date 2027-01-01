// cv_ffi::scene against the real Rust library: C++ reads and changes the hierarchy and the components of an ECS
// and of an OOP scene through the same calls (OOP plan, milestone O10).

#include <gtest/gtest.h>
#include <string>
#include <vector>

#include "cv-ffi/Scene.hpp"

namespace {

using cv_ffi::scene::ErrorKind;
using cv_ffi::scene::ObjectId;
using cv_ffi::scene::ObjectModel;
using cv_ffi::scene::Scene;

constexpr const char* kTransform = "object_system::Transform";
constexpr const char* kAtOrigin = R"({"translation": {"x": 0.0, "y": 0.0, "z": 0.0},
    "rotation": {"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0}, "scale": {"x": 1.0, "y": 1.0, "z": 1.0}})";
constexpr const char* kMoved = R"({"translation": {"x": 4.5, "y": 0.0, "z": 0.0},
    "rotation": {"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0}, "scale": {"x": 1.0, "y": 1.0, "z": 1.0}})";

class SceneTest : public testing::TestWithParam<ObjectModel>
{};

TEST_P(SceneTest, ReadsAndChangesTheHierarchy)
{
    auto scene = Scene::Create(GetParam());
    ASSERT_TRUE(scene.has_value());
    EXPECT_EQ(scene->Model().value(), GetParam());

    const ObjectId root = scene->CreateObject("root").value();
    const ObjectId child = scene->CreateObject("child", root).value();
    EXPECT_EQ(scene->ObjectCount().value(), 2U);
    EXPECT_EQ(scene->Roots().value(), std::vector<ObjectId>{root});
    EXPECT_EQ(scene->Children(root).value(), std::vector<ObjectId>{child});
    EXPECT_EQ(scene->Parent(child).value(), root);
    EXPECT_FALSE(scene->Parent(root).value().has_value());

    ASSERT_TRUE(scene->SetName(child, "kid").has_value());
    EXPECT_EQ(scene->Name(child).value(), "kid");
    ASSERT_TRUE(scene->SetEnabled(root, false).has_value());
    EXPECT_TRUE(scene->IsEnabled(child).value());
    EXPECT_FALSE(scene->IsActive(child).value());
    EXPECT_EQ(scene->FindByUuid(scene->Uuid(child).value()).value(), child);

    const auto cycle = scene->SetParent(root, child);
    ASSERT_FALSE(cycle.has_value());
    EXPECT_EQ(cycle.error().kind, ErrorKind::HierarchyCycle);
    ASSERT_TRUE(scene->SetParent(child, std::nullopt).has_value());
    EXPECT_EQ(scene->Roots().value().size(), 2U);

    ASSERT_TRUE(scene->DestroyObject(child).has_value());
    EXPECT_EQ(scene->Name(child).error().kind, ErrorKind::UnknownObject);
}

TEST_P(SceneTest, ReadsAndChangesComponents)
{
    auto scene = Scene::Create(GetParam()).value();
    const ObjectId object = scene.CreateObject("thing").value();

    ASSERT_TRUE(scene.AddComponent(object, kTransform, kAtOrigin).has_value());
    EXPECT_EQ(scene.ComponentTypes(object).value(), std::vector<std::string>{kTransform});
    ASSERT_TRUE(scene.SetComponent(object, kTransform, kMoved).has_value());
    const std::string moved = scene.GetComponent(object, kTransform).value();
    EXPECT_NE(moved.find("4.5"), std::string::npos) << moved;

    const auto refused = scene.SetComponent(object, kTransform, R"({"nope": 1})");
    ASSERT_FALSE(refused.has_value());
    EXPECT_EQ(refused.error().kind, ErrorKind::InvalidData);
    EXPECT_EQ(scene.GetComponent(object, kTransform).value(), moved);
    EXPECT_EQ(scene.AddComponent(object, "game::Nothing", "{}").error().kind, ErrorKind::NotRegistered);

    ASSERT_TRUE(scene.Update(0.016F).has_value());
    ASSERT_TRUE(scene.RemoveComponent(object, kTransform).has_value());
    EXPECT_EQ(scene.GetComponent(object, kTransform).error().kind, ErrorKind::ComponentMissing);
}

TEST_P(SceneTest, ASceneMovesToTheOtherModel)
{
    auto scene = Scene::Create(GetParam()).value();
    const ObjectId root = scene.CreateObject("root").value();
    const ObjectId child = scene.CreateObject("child", root).value();
    ASSERT_TRUE(scene.AddComponent(child, kTransform, kMoved).has_value());

    const ObjectModel other = GetParam() == ObjectModel::Ecs ? ObjectModel::Oop : ObjectModel::Ecs;
    auto loaded = Scene::Create(other).value();
    ASSERT_TRUE(loaded.LoadJson(scene.SaveJson().value()).has_value());
    const ObjectId loadedChild = loaded.FindByUuid(scene.Uuid(child).value()).value().value();
    EXPECT_EQ(loaded.Name(loadedChild).value(), "child");
    EXPECT_EQ(loaded.GetComponent(loadedChild, kTransform).value(), scene.GetComponent(child, kTransform).value());
}

TEST(SceneHandleTest, AMovedFromSceneIsRefused)
{
    auto first = Scene::Create(ObjectModel::Oop).value();
    const Scene second = std::move(first);
    EXPECT_TRUE(second.IsValid());
    // NOLINTNEXTLINE(bugprone-use-after-move): the moved-from state is what is tested.
    EXPECT_EQ(first.ObjectCount().error().kind, ErrorKind::InvalidArgument);
}

INSTANTIATE_TEST_SUITE_P(
    Models,
    SceneTest,
    testing::Values(ObjectModel::Ecs, ObjectModel::Oop),
    [](const testing::TestParamInfo<ObjectModel>& model) { return model.param == ObjectModel::Ecs ? "Ecs" : "Oop"; }
);

} // namespace
