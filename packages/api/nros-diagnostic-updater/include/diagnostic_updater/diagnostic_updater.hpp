// SPDX-License-Identifier: Apache-2.0
//
// diagnostic_updater.hpp
//
// nano-ros's `diagnostic_updater::Updater` — lets a ROS 2 node that
// publishes `diagnostic_msgs/DiagnosticArray` through the upstream Updater
// compile + run against nano-ros without source edits.
//
// Surface mirrored from upstream `diagnostic_updater::Updater`:
//   * Constructor `Updater(rclcpp::Node::SharedPtr node, double period = 1.0)`
//     and `Updater(rclcpp::Node::SharedPtr node, double, double freq_hz)`.
//     As upstream's, it declares `diagnostic_updater.period` (default: the
//     given period) and `diagnostic_updater.use_fqn` (default: false), or
//     reads them if the node already has them, so a parameter file sets the
//     publish period. A status is published as `<node name>: <task name>`,
//     the node's fully-qualified name when `use_fqn` is true.
//   * `add(name, std::function<void(DiagnosticStatusWrapper&)>)`.
//   * `add(name, T* obj, void (T::*method)(DiagnosticStatusWrapper&))`.
//   * `setHardwareID(id)` / `getHardwareID()`.
//   * `force_update()` — publish immediately.
//   * A wall timer at `period` publishes, as upstream's does: 18 of Autoware
//     0.45's 55 `Updater` users never call `update()` themselves, so without it
//     they compiled and published no `/diagnostics` at all.
//   * `update()` — publish if `period_` has elapsed since last publish (no-op
//     otherwise), for a caller that drives it from its own loop as well.
//   * `broadcast(level, message)` — publishes a single status with the given
//     summary, no add(...)s.
//   * `DiagnosticTask`, `GenericFunctionDiagnosticTask` /
//     `FunctionDiagnosticTask` and `CompositeDiagnosticTask`, and
//     `add(DiagnosticTask&)`. The statistics tasks built on them
//     are in `update_functions.hpp`, the topic monitors in `publisher.hpp`.

#ifndef NROS_DIAGNOSTIC_UPDATER_DIAGNOSTIC_UPDATER_HPP
#define NROS_DIAGNOSTIC_UPDATER_DIAGNOSTIC_UPDATER_HPP

#include <chrono>
#include <functional>
#include <memory>
#include <string>
#include <type_traits>
#include <utility>
#include <vector>

#include <rclcpp/rclcpp.hpp>

#include <diagnostic_msgs/msg/diagnostic_array.hpp>
#include <diagnostic_msgs/msg/diagnostic_status.hpp>

#include "diagnostic_updater/diagnostic_status_wrapper.hpp"

namespace diagnostic_updater {

/// Upstream's `DiagnosticTask`: a named producer of one status.
///
/// An `Updater` holds a REFERENCE to a task added with `add(DiagnosticTask&)`,
/// as upstream's does, so the task must outlive the updater or be removed from
/// it first; a node that declares both as members declares the task first.
class DiagnosticTask {
  public:
    explicit DiagnosticTask(const std::string name) : name_(name) {}
    virtual ~DiagnosticTask() {}

    const std::string& getName() { return name_; }

    /// Fill in `stat`. Called by the updater on every publish.
    virtual void run(DiagnosticStatusWrapper& stat) = 0;

  private:
    const std::string name_;
};

/// Upstream's `GenericFunctionDiagnosticTask<T>`: a task whose `run` is a
/// function taking `T&`, for a `T` derived from `DiagnosticStatusWrapper`.
template <class T> class GenericFunctionDiagnosticTask : public DiagnosticTask {
  public:
    GenericFunctionDiagnosticTask(const std::string& name, std::function<void(T&)> fn)
        : DiagnosticTask(name), fn_(std::move(fn)) {}

    void run(DiagnosticStatusWrapper& stat) override { fn_(stat); }

  private:
    const std::function<void(T&)> fn_;
};

using FunctionDiagnosticTask = GenericFunctionDiagnosticTask<DiagnosticStatusWrapper>;

/// Upstream's `CompositeDiagnosticTask`: several tasks reported as ONE status.
/// Each child runs on the status as the caller handed it in, and the summaries
/// are merged worst-first by `DiagnosticStatusWrapper::mergeSummary`, so the
/// level is the worst child's and the message joins every non-OK child's. The
/// key/value pairs accumulate across children.
class CompositeDiagnosticTask : public DiagnosticTask {
  public:
    explicit CompositeDiagnosticTask(const std::string name) : DiagnosticTask(name) {}

    void run(DiagnosticStatusWrapper& stat) override {
        DiagnosticStatusWrapper combined_summary;
        DiagnosticStatusWrapper original_summary;
        original_summary.summary(stat);
        for (DiagnosticTask* task : tasks_) {
            stat.summary(original_summary);
            task->run(stat);
            combined_summary.mergeSummary(stat);
        }
        stat.summary(combined_summary);
    }

    /// Add a child. Held by pointer, as upstream holds it: the child must
    /// outlive this task.
    void addTask(DiagnosticTask* t) { tasks_.push_back(t); }

  private:
    std::vector<DiagnosticTask*> tasks_;
};

class Updater {
  public:
    using TaskCallback = std::function<void(DiagnosticStatusWrapper&)>;

    Updater(rclcpp::Node::SharedPtr node, double period_seconds = 1.0)
        : node_(std::move(node)), period_seconds_(period_seconds > 0.0 ? period_seconds : 1.0),
          last_publish_(std::chrono::steady_clock::now()) {
        if (node_) {
            read_parameters();
            publisher_ = node_->create_publisher<::diagnostic_msgs::msg::DiagnosticArray>(
                "/diagnostics", rclcpp::QoS(10));
            start_timer();
        }
    }

    // Upstream's `template <class NodeT> Updater(NodeT node, ...)` takes a raw
    // node pointer too: `diagnostic_updater::Updater updater_{this};` is the
    // member every Autoware node declares.
    template <typename NodeT, typename = typename std::enable_if<
                                  std::is_convertible<NodeT*, rclcpp::Node*>::value>::type>
    explicit Updater(NodeT* node, double period_seconds = 1.0)
        : Updater(rclcpp::Node::SharedPtr(static_cast<rclcpp::Node*>(node)), period_seconds) {}

    // The timer captures `this`, and dropping its handle would leave it firing.
    ~Updater() { timer_.reset(); }

    // Legacy upstream form: (node, period_seconds, frequency_hz). Frequency
    // arg is ignored — `period_seconds` wins.
    Updater(rclcpp::Node::SharedPtr node, double period_seconds, double /*freq_hz*/)
        : Updater(std::move(node), period_seconds) {}

    Updater(const Updater&) = delete;
    Updater& operator=(const Updater&) = delete;

    // --- hardware id --------------------------------------------------------
    void setHardwareID(const std::string& id) { hardware_id_ = id; }
    const std::string& getHardwareID() const { return hardware_id_; }
    // Snake-case alias the older Autoware code uses.
    void set_hardware_id(const std::string& id) { setHardwareID(id); }

    // --- task registration --------------------------------------------------
    void add(const std::string& name, TaskCallback callback) {
        tasks_.emplace_back(name, std::move(callback));
    }

    template <typename T>
    void add(const std::string& name, T* obj, void (T::*method)(DiagnosticStatusWrapper&)) {
        add(name, [obj, method](DiagnosticStatusWrapper& w) { (obj->*method)(w); });
    }

    /// Upstream's `add(DiagnosticTask&)`: reported under the
    /// task's own name. The updater keeps a reference — see `DiagnosticTask`.
    void add(DiagnosticTask& task) {
        DiagnosticTask* t = &task;
        add(task.getName(), [t](DiagnosticStatusWrapper& w) { t->run(w); });
    }

    void removeByName(const std::string& name) {
        for (auto it = tasks_.begin(); it != tasks_.end();) {
            if (it->first == name) {
                it = tasks_.erase(it);
            } else {
                ++it;
            }
        }
    }

    // --- publish ------------------------------------------------------------
    void force_update() { publish_now(); }

    void update() {
        const auto now = std::chrono::steady_clock::now();
        const auto elapsed = std::chrono::duration<double>(now - last_publish_).count();
        if (elapsed >= period_seconds_) {
            publish_now();
        }
    }

    void broadcast(uint8_t level, const std::string& message) {
        if (!publisher_) {
            return;
        }
        ::diagnostic_msgs::msg::DiagnosticArray array;
        ::diagnostic_msgs::msg::DiagnosticStatus status;
        status.level = level;
        const std::string name = status_name("");
        status.name = name.c_str();
        status.message = message.c_str();
        status.hardware_id = hardware_id_.c_str();
        array.status.push_back(std::move(status));
        publisher_->publish(array);
        last_publish_ = std::chrono::steady_clock::now();
    }

    void setPeriod(double period_seconds) {
        period_seconds_ = period_seconds > 0.0 ? period_seconds : period_seconds_;
        if (node_) {
            timer_.reset();
            start_timer();
        }
    }

    double getPeriod() const { return period_seconds_; }

  private:
    using Task = std::pair<std::string, TaskCallback>;

    /// Upstream's parameter handshake: a parameter the node already has is
    /// read (a second updater on one node, or an earlier declaration), and
    /// otherwise declared with the constructor's value as its default, which
    /// a parameter-file override replaces. A value the store cannot hold
    /// leaves the constructor's value in force.
    void read_parameters() {
        const ::rclcpp::ParameterValue period = parameter_or_declare(
            "diagnostic_updater.period", ::rclcpp::ParameterValue(period_seconds_));
        if (period.get_type() == ::rclcpp::PARAMETER_DOUBLE && period.as_double() > 0.0) {
            period_seconds_ = period.as_double();
        }
        const ::rclcpp::ParameterValue use_fqn =
            parameter_or_declare("diagnostic_updater.use_fqn", ::rclcpp::ParameterValue(false));
        const bool fqn = use_fqn.get_type() == ::rclcpp::PARAMETER_BOOL && use_fqn.as_bool();
        node_name_ = fqn ? fully_qualified_name() : std::string(node_->get_name());
    }

    ::rclcpp::ParameterValue parameter_or_declare(const char* name,
                                                  const ::rclcpp::ParameterValue& fallback) {
        ::rclcpp::Parameter existing;
        if (node_->has_parameter(name) && node_->get_parameter(name, existing)) {
            return existing.get_parameter_value();
        }
        return node_->declare_parameter(name, fallback);
    }

    std::string fully_qualified_name() const {
        char buf[256];
        size_t len = 0;
        if (!node_->get_fully_qualified_name(buf, sizeof(buf), &len).ok()) {
            return std::string(node_->get_name());
        }
        return std::string(buf, len);
    }

    /// Upstream's published name: `<node name>: <task name>`.
    std::string status_name(const std::string& task) const {
        return node_name_.empty() ? task : node_name_ + ": " + task;
    }

    void start_timer() {
        timer_ = node_->create_wall_timer(
            rclcpp::Duration::from_nanoseconds(static_cast<int64_t>(period_seconds_ * 1e9)),
            [this]() { publish_now(); });
    }

    void publish_now() {
        if (!publisher_) {
            return;
        }
        ::diagnostic_msgs::msg::DiagnosticArray array;
        for (const auto& task : tasks_) {
            DiagnosticStatusWrapper w;
            task.second(w);
            const std::string name = status_name(task.first);
            w.name = name.c_str();
            w.hardware_id = hardware_id_.c_str();
            array.status.push_back(static_cast<::diagnostic_msgs::msg::DiagnosticStatus>(w));
        }
        publisher_->publish(array);
        last_publish_ = std::chrono::steady_clock::now();
    }

    rclcpp::Node::SharedPtr node_;
    double period_seconds_;
    std::string node_name_;
    std::chrono::steady_clock::time_point last_publish_;
    std::string hardware_id_;
    std::vector<Task> tasks_;
    // The nested alias, never `std::shared_ptr<...>`. nano-ros
    // spells a publisher handle `rclcpp::SharedPublisher<Publisher<M>>`; upstream spells it
    // `std::shared_ptr`. Only the alias compiles against both.
    ::rclcpp::Publisher<::diagnostic_msgs::msg::DiagnosticArray>::SharedPtr publisher_;
    ::rclcpp::TimerBase::SharedPtr timer_;
};

} // namespace diagnostic_updater

#endif // NROS_DIAGNOSTIC_UPDATER_DIAGNOSTIC_UPDATER_HPP
