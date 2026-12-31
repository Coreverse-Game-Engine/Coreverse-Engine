#!/usr/bin/env bash
# Shows the result of devkit/scripts/run_cpp_validation.py in the job summary and, when a
# phase did not pass, the tail of the logs that explain it (no artifact upload needed).
# Usage: validation-logs.sh <job name>
set -u

job="${1:-validation}"
logs="logs"

if [ ! -d "$logs" ]; then
    echo "No logs directory: the validation did not get far enough to write logs."
    exit 0
fi

summary="$logs/summary.txt"
{
    echo "### C++ validation ($job)"
    echo '```'
    cat "$summary" 2>/dev/null || echo "(no summary.txt)"
    echo '```'
} >> "${GITHUB_STEP_SUMMARY:-/dev/null}"

if grep -q "ALL PHASES PASSED" "$summary" 2>/dev/null; then
    exit 0
fi

echo "::warning::C++ validation ($job) did not pass; the logs follow."
for pattern in "summary.txt" "tool_versions.log" "*_configure.log" "*_build.log" \
               "*_ctest_console.log" "*_report.txt" "debugger_under_debugger.log" "*_loader_diagnosis.log" \
               "*_vulkan_layer.log"; do
    for file in "$logs"/$pattern; do
        [ -f "$file" ] || continue
        echo "::group::$file"
        tail -n 150 "$file"
        echo "::endgroup::"
    done
done
exit 0
