#ifndef PURPLE_GUI_H
#define PURPLE_GUI_H
#include <stddef.h>
#include <stdint.h>

#define PURPLE_GUI_ABI_VERSION 1
#define PURPLE_GUI_CONSOLE 0x01
#define PURPLE_GUI_WINDOWS 0x02
#define PURPLE_GUI_SHELL 0x04
#define PURPLE_GUI_SHELL_OUTPUT_SIZE 4096
#define PURPLE_GUI_SHELL_PROMPT_SIZE 96

enum purple_gui_call {
    PURPLE_GUI_VERSION = 0x1100,
    PURPLE_GUI_STARTUP = 0x1101,
    PURPLE_GUI_CREATE = 0x1102,
    PURPLE_GUI_CLOSE = 0x1103,
    PURPLE_GUI_PRESENT = 0x1104,
    PURPLE_GUI_POLL = 0x1105,
    PURPLE_GUI_SIZE = 0x1106,
    PURPLE_GUI_LOG = 0x1107,
    PURPLE_GUI_MAP = 0x1108,
    PURPLE_GUI_UNMAP = 0x1109,
    PURPLE_GUI_SHELL_COMMAND = 0x110a,
    PURPLE_GUI_SHELL_PROMPT = 0x110b,
    PURPLE_GUI_WINDOW_GLASS = 0x110c,
    PURPLE_GUI_PREFERENCE_GET = 0x110e,
    PURPLE_GUI_PREFERENCE_SET = 0x110f,
    PURPLE_GUI_NOTIFICATION_SEND = 0x1110,
    PURPLE_GUI_CLIPBOARD_PUSH = 0x1111,
    PURPLE_GUI_CLIPBOARD_GET = 0x1112,
    PURPLE_GUI_INSTALL_APP = 0x1113,
    PURPLE_GUI_REMOVE_APP = 0x1114,
    PURPLE_GUI_DESKTOP_PIN_SET = 0x1115,
    PURPLE_GUI_ACCOUNT_PROFILE_INFO = 0x1116,
    PURPLE_GUI_ACCOUNT_PROFILE_SWITCH = 0x1117,
    PURPLE_GUI_GLASSY_QUERY = 0x1120,
    PURPLE_GUI_APP_MENU_EXPORT = 0x1121,
    PURPLE_GUI_FILE_PICKER = 0x1122,
    PURPLE_GUI_CLIPBOARD_TYPED = 0x1123
};

/* Glassy Engine read-only query operations (PURPLE_GUI_GLASSY_QUERY).
 * The request is {op, arg}; the response is little-endian uint32 words.
 *  CAPABILITIES: profile, fallback tier, capability mask, max blur (f32 bits),
 *                max layers.
 *  MATERIAL:     arg = preset index; tint ARGB then f32 bits for opacity,
 *                blur, refraction, curvature, highlight, reflection,
 *                specular, saturation, brightness, edge, fresnel, shadow.
 *  PROFILE:      profile, motion scale (f32 bits), packed quality levels,
 *                reduced-motion request, high-contrast override. */
enum purple_glassy_query {
    PURPLE_GLASSY_CAPABILITIES = 0,
    PURPLE_GLASSY_MATERIAL = 1,
    PURPLE_GLASSY_PROFILE = 2
};

struct purple_glassy_request {
    uint32_t op;
    uint32_t arg;
};

enum purple_gui_notification_level {
    PURPLE_GUI_NOTIFICATION_INFO = 0,
    PURPLE_GUI_NOTIFICATION_SUCCESS = 1,
    PURPLE_GUI_NOTIFICATION_WARNING = 2,
    PURPLE_GUI_NOTIFICATION_ERROR = 3
};

enum purple_gui_event_kind {
    PURPLE_GUI_POINTER = 1,
    PURPLE_GUI_KEY = 2,
    PURPLE_GUI_FOCUS = 3,
    PURPLE_GUI_CLOSE_REQUEST = 4,
    PURPLE_GUI_RESIZE = 5,
    PURPLE_GUI_OVERFLOW = 6,
    PURPLE_GUI_MENU_ACTION = 7
};

struct purple_gui_startup {
    uint64_t version;
    uint64_t window;
    uint64_t width;
    uint64_t height;
    const void *resources;
    uint64_t resources_size;
    const void *metadata;
    uint64_t metadata_size;
};

struct purple_gui_event {
    uint32_t kind;
    int32_t x;
    int32_t y;
    uint32_t detail;
};

static inline int64_t purple_gui_syscall(uint64_t number, uint64_t a, uint64_t b, uint64_t c)
{
    int64_t result;
    __asm__ volatile("syscall" : "=a"(result)
                     : "a"(number), "D"(a), "S"(b), "d"(c)
                     : "rcx", "r11", "memory", "cc");
    return result;
}

static inline const struct purple_gui_startup *purple_gui_get_startup(void)
{
    int64_t result = purple_gui_syscall(PURPLE_GUI_STARTUP, 0, 0, 0);
    return result > 0 ? (const struct purple_gui_startup *)(uintptr_t)result : NULL;
}

static inline int64_t purple_gui_create(const char *title, uint64_t width, uint64_t height)
{
    return purple_gui_syscall(PURPLE_GUI_CREATE, (uintptr_t)title, width, height);
}

static inline int64_t purple_gui_present(uint64_t window, const uint32_t *pixels, size_t bytes)
{
    return purple_gui_syscall(PURPLE_GUI_PRESENT, window, (uintptr_t)pixels, bytes);
}

/* Enable live blurred acrylic and ARGB8888 presentation for an owned window.
 * Call before presenting; alpha zero shows the compositor backdrop. */
static inline int64_t purple_gui_set_glass(uint64_t window, int enabled)
{
    return purple_gui_syscall(PURPLE_GUI_WINDOW_GLASS, window, (uint64_t)!!enabled, 0);
}

/* Preference values are printable ASCII, at most 64 bytes. Read returns the
 * value length; write returns 0 for disk-persisted and 1 for session-only. */
static inline int64_t purple_gui_preference_get(const char *key, char *value, size_t capacity)
{
    return purple_gui_syscall(PURPLE_GUI_PREFERENCE_GET,
                              (uintptr_t)key, (uintptr_t)value, capacity);
}

static inline int64_t purple_gui_preference_set(const char *key, const char *value, size_t length)
{
    return purple_gui_syscall(PURPLE_GUI_PREFERENCE_SET,
                              (uintptr_t)key, (uintptr_t)value, length);
}

static inline int64_t purple_gui_notify(const char *title, const char *body, uint64_t level)
{
    return purple_gui_syscall(PURPLE_GUI_NOTIFICATION_SEND,
                              (uintptr_t)title, (uintptr_t)body, level);
}

/* Private text is ignored by the shared history. */
static inline int64_t purple_gui_clipboard_push(const char *text, int is_private)
{
    return purple_gui_syscall(PURPLE_GUI_CLIPBOARD_PUSH,
                              (uintptr_t)text, (uint64_t)!!is_private, 0);
}

/* Reads history only while this app owns the focused window. */
static inline int64_t purple_gui_clipboard_get(uint64_t newest_index, char *output, size_t capacity)
{
    return purple_gui_syscall(PURPLE_GUI_CLIPBOARD_GET,
                              newest_index, (uintptr_t)output, capacity);
}

/* Install a signed, APTRUST1-authorized GUI app bundle from the active user's home. */
static inline int64_t purple_gui_install_app(const char *home_bundle_path)
{
    return purple_gui_syscall(PURPLE_GUI_INSTALL_APP, (uintptr_t)home_bundle_path, 0, 0);
}

static inline int64_t purple_gui_remove_app(const char *home_bundle_path)
{
    return purple_gui_syscall(PURPLE_GUI_REMOVE_APP, (uintptr_t)home_bundle_path, 0, 0);
}

/* Configure a persistent 6 to 12 digit per-profile session PIN (purple.settings only). */
static inline int64_t purple_gui_set_session_pin(const char *pin)
{
    return purple_gui_syscall(PURPLE_GUI_DESKTOP_PIN_SET, (uintptr_t)pin, 0, 0);
}

/* Information packs profile count in the high 32 bits and active index low. */
static inline int64_t purple_gui_account_profile_info(void)
{
    return purple_gui_syscall(PURPLE_GUI_ACCOUNT_PROFILE_INFO, 0, 0, 0);
}

static inline int64_t purple_gui_account_profile_switch(uint64_t index)
{
    return purple_gui_syscall(PURPLE_GUI_ACCOUNT_PROFILE_SWITCH, index, 0, 0);
}

static inline int64_t purple_gui_poll(uint64_t window, struct purple_gui_event *event)
{
    return purple_gui_syscall(PURPLE_GUI_POLL, window, (uintptr_t)event, 0);
}

/* Read-only Glassy Engine query; returns bytes written or a negative errno. */
static inline int64_t purple_gui_glassy_query(uint32_t op, uint32_t arg,
                                              uint32_t *response, size_t capacity)
{
    struct purple_glassy_request request = { op, arg };
    return purple_gui_syscall(PURPLE_GUI_GLASSY_QUERY,
                              (uintptr_t)&request, (uintptr_t)response, capacity);
}

static inline void purple_gui_yield(void)
{
    (void)purple_gui_syscall(24, 0, 0, 0);
}

static inline int64_t purple_gui_export_menus(uint64_t window, const char *spec, size_t len)
{
    return purple_gui_syscall(PURPLE_GUI_APP_MENU_EXPORT, window, (uintptr_t)spec, len);
}

#endif
