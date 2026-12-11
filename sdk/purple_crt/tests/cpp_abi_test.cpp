#include "../include/purple_libc.h"
#include "../include/pthread.h"
#include "../../purple_gecko_shim/include/purple_gecko_widget.h"

extern "C" int purple_cpp_main(void) {
  GeckoPlatformCapabilities caps = purple_gecko_capabilities();
  if (!caps.wx_enforced || caps.hardware_3d_verified) {
    return 2;
  }
  if (purple_gecko_validate_wx(0x2 | 0x4)) {
    return 3;
  }

  pthread_mutex_t mtx = PTHREAD_MUTEX_INITIALIZER;
  if (pthread_mutex_init(&mtx, 0) != 0) return 10;
  if (pthread_mutex_lock(&mtx) != 0) return 11;
  if (pthread_mutex_trylock(&mtx) != 16) return 12;
  if (pthread_mutex_unlock(&mtx) != 0) return 13;
  if (pthread_mutex_destroy(&mtx) != 0) return 14;

  pthread_cond_t cv = PTHREAD_COND_INITIALIZER;
  if (pthread_cond_init(&cv, 0) != 0) return 15;
  if (pthread_cond_signal(&cv) != 0) return 16;
  if (pthread_cond_broadcast(&cv) != 0) return 17;
  if (pthread_cond_destroy(&cv) != 0) return 18;

  pthread_key_t key = 0;
  if (pthread_key_create(&key, 0) != 0) return 19;
  int dummy = 42;
  if (pthread_setspecific(key, &dummy) != 0) return 20;
  if (pthread_getspecific(key) != &dummy) return 21;
  if (pthread_key_delete(key) != 0) return 22;

  void* buf = malloc(256);
  if (!buf) return 23;
  memset(buf, 0xA5, 256);
  free(buf);
  return 0;
}
