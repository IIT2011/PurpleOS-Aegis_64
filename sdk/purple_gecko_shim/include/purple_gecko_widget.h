/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

#ifndef PURPLE_GECKO_WIDGET_H
#define PURPLE_GECKO_WIDGET_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct GeckoWindowEvent {
  uint32_t kind;
  uint32_t arg0;
  uint32_t arg1;
  uint32_t detail;
} GeckoWindowEvent;

typedef struct GeckoPlatformCapabilities {
  bool hardware_3d_verified;
  bool multiprocess_fork_supported;
  bool wx_enforced;
  bool native_notifications;
  bool native_global_bar;
  bool swgl_software_compositor;
} GeckoPlatformCapabilities;

GeckoPlatformCapabilities purple_gecko_capabilities(void);
bool purple_gecko_validate_wx(int32_t prot);
int64_t purple_widget_create(const uint8_t* title_ptr, size_t title_len,
                             uint32_t width, uint32_t height);
int64_t purple_widget_destroy(int64_t handle);
int64_t purple_widget_present_argb32(int64_t handle, const uint32_t* pixels,
                                     uint32_t width, uint32_t height);
int64_t purple_widget_poll_event(int64_t handle, GeckoWindowEvent* out_event);
int64_t purple_widget_notify(const uint8_t* title_ptr, size_t title_len,
                             const uint8_t* body_ptr, size_t body_len,
                             uint32_t level);
int64_t purple_widget_drop_sandbox_caps(uint64_t keep_mask);

#ifdef __cplusplus
}
#endif

#endif /* PURPLE_GECKO_WIDGET_H */
