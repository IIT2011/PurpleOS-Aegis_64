/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

#ifndef nsAppShell_h_
#define nsAppShell_h_

#include "nsBaseAppShell.h"

/**
 * Aegis64 app shell: nsBaseAppShell driven by a self-pipe.
 *
 * ScheduleNativeEventCallback() writes a byte to the pipe from any
 * thread; ProcessNextNativeEvent() poll()s the pipe on the main thread
 * and forwards to NativeEventCallback(). Native Purple input devices
 * join the same poll set in the native widget gate.
 */
class nsAppShell : public nsBaseAppShell {
 public:
  nsAppShell();
  ~nsAppShell();

  nsresult Init();

  void ScheduleNativeEventCallback() override;
  bool ProcessNextNativeEvent(bool mayWait) override;

 private:
  int mReadFd = -1;
  int mWriteFd = -1;
};

#endif  // defined nsAppShell_h_
