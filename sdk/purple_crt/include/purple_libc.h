#ifndef PURPLE_LIBC_H
#define PURPLE_LIBC_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

int64_t purple_syscall3(uint64_t num, uint64_t a1, uint64_t a2, uint64_t a3);
void* malloc(size_t size);
void free(void* ptr);
void abort(void);
void* memcpy(void* dst, const void* src, size_t n);
void* memmove(void* dst, const void* src, size_t n);
void* memset(void* dst, int c, size_t n);
int memcmp(const void* a, const void* b, size_t n);
size_t strlen(const char* s);
int64_t purple_futex_wait(volatile uint32_t* uaddr, uint32_t expected);
int64_t purple_futex_wake(volatile uint32_t* uaddr, uint32_t count);

#ifdef __cplusplus
}
#endif

#endif /* PURPLE_LIBC_H */
