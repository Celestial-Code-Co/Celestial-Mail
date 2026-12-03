#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <windows.h>

#include <algorithm>
#include <cmath>

#include "flutter_window.h"
#include "utils.h"

namespace {

constexpr int kSplashLogicalWidth = 380;
constexpr int kSplashLogicalHeight = 236;

void ComputeCenteredSplashGeometry(Win32Window::Point& origin,
                                   Win32Window::Size& size) {
  size = Win32Window::Size(kSplashLogicalWidth, kSplashLogicalHeight);
  const POINT primary_point = {0, 0};
  HMONITOR monitor =
      MonitorFromPoint(primary_point, MONITOR_DEFAULTTOPRIMARY);
  MONITORINFO monitor_info = {};
  monitor_info.cbSize = sizeof(MONITORINFO);
  if (!GetMonitorInfoW(monitor, &monitor_info)) {
    origin = Win32Window::Point(100, 100);
    return;
  }

  UINT dpi = FlutterDesktopGetDpiForMonitor(monitor);
  double scale_factor = dpi > 0 ? dpi / 96.0 : 1.0;

  const RECT& work = monitor_info.rcWork;
  const double work_width = static_cast<double>(work.right - work.left);
  const double work_height = static_cast<double>(work.bottom - work.top);
  const double splash_phys_w = kSplashLogicalWidth * scale_factor;
  const double splash_phys_h = kSplashLogicalHeight * scale_factor;

  const int phys_x = static_cast<int>(
      std::lround(work.left + (work_width - splash_phys_w) / 2.0));
  const int phys_y = static_cast<int>(
      std::lround(work.top + (work_height - splash_phys_h) / 2.0));

  const int logical_x =
      std::max(0, static_cast<int>(std::lround(phys_x / scale_factor)));
  const int logical_y =
      std::max(0, static_cast<int>(std::lround(phys_y / scale_factor)));
  origin = Win32Window::Point(static_cast<unsigned int>(logical_x),
                              static_cast<unsigned int>(logical_y));
}

}  // namespace

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  flutter::DartProject project(L"data");

  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  FlutterWindow window(project);
  Win32Window::Point origin(0, 0);
  Win32Window::Size size(kSplashLogicalWidth, kSplashLogicalHeight);
  ComputeCenteredSplashGeometry(origin, size);
  if (!window.Create(L"CELESTIAL Mail", origin, size)) {
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0)) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  ::CoUninitialize();
  return EXIT_SUCCESS;
}
