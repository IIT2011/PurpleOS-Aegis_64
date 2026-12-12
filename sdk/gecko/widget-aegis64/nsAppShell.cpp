/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

#include "nsAppShell.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <unistd.h>

#include "HeadlessScreenHelper.h"
#include "mozilla/Hal.h"
#include "mozilla/widget/ScreenManager.h"
#include "nsXULAppAPI.h"

using namespace mozilla;
using namespace mozilla::widget;

nsAppShell::nsAppShell() = default;

nsAppShell::~nsAppShell() {
  if (mReadFd >= 0) {
    close(mReadFd);
  }
  if (mWriteFd >= 0) {
    close(mWriteFd);
  }
}

nsresult nsAppShell::Init() {
  mozilla::hal::Init();

  int fds[2];
  if (pipe2(fds, O_NONBLOCK | O_CLOEXEC) != 0) {
    return NS_ERROR_FAILURE;
  }
  mReadFd = fds[0];
  mWriteFd = fds[1];

  if (XRE_IsParentProcess()) {
    ScreenManager& screenManager = ScreenManager::GetSingleton();
    screenManager.SetHelper(std::make_unique<HeadlessScreenHelper>());
  }

  return nsBaseAppShell::Init();
}

void nsAppShell::ScheduleNativeEventCallback() {
  if (mWriteFd < 0) {
    return;
  }
  // One byte is enough; EAGAIN means a wakeup is already queued.
  ssize_t ignored = write(mWriteFd, "w", 1);
  (void)ignored;
}

bool nsAppShell::ProcessNextNativeEvent(bool mayWait) {
  struct pollfd pfd = {mReadFd, POLLIN, 0};
  int timeout = mayWait ? -1 : 0;
  int rv;
  do {
    rv = poll(&pfd, 1, timeout);
  } while (rv < 0 && errno == EINTR);

  if (rv <= 0) {
    return false;
  }
  if (pfd.revents & (POLLIN | POLLERR | POLLHUP)) {
    char buf[64];
    ssize_t ignored = read(mReadFd, buf, sizeof(buf));
    (void)ignored;
    NativeEventCallback();
    return true;
  }
  return false;
}
