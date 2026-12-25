/* SoX Resampler Library      Copyright (c) 2007-13 robs@users.sourceforge.net
 * Licence for this file: LGPL v2.1                  See LICENCE for details. */

/* Concurrent Control with "Readers" and "Writers", P.J. Courtois et al, 1971 */

#if !defined soxr_ccrw2_included
#define soxr_ccrw2_included

#if defined SOXR_LIB
#include "internal.h"
#endif

#if defined _OPENMP

#include <omp.h>

typedef struct {
  int readcount, writecount; /* initial value = 0 */
  omp_lock_t mutex_1, mutex_2, mutex_3, w, r; /* initial value = 1 */
} ccrw2_t; /* Problem #2: `writers-preference' */

#define ccrw2_become_reader(p) do {\
  omp_set_lock(&p.mutex_3);\
    omp_set_lock(&p.r);\
      omp_set_lock(&p.mutex_1);\
        if (++p.readcount == 1) omp_set_lock(&p.w);\
      omp_unset_lock(&p.mutex_1);\
    omp_unset_lock(&p.r);\
  omp_unset_lock(&p.mutex_3);\
} while (0)
#define ccrw2_cease_reading(p) do {\
  omp_set_lock(&p.mutex_1);\
    if (!--p.readcount) omp_unset_lock(&p.w);\
  omp_unset_lock(&p.mutex_1);\
} while (0)
#define ccrw2_become_writer(p) do {\
  omp_set_lock(&p.mutex_2);\
    if (++p.writecount == 1) omp_set_lock(&p.r);\
  omp_unset_lock(&p.mutex_2);\
  omp_set_lock(&p.w);\
} while (0)
#define ccrw2_cease_writing(p) do {\
  omp_unset_lock(&p.w);\
  omp_set_lock(&p.mutex_2);\
    if (!--p.writecount) omp_unset_lock(&p.r);\
  omp_unset_lock(&p.mutex_2);\
} while (0)
#define ccrw2_init(p) do {\
  omp_init_lock(&p.mutex_1);\
  omp_init_lock(&p.mutex_2);\
  omp_init_lock(&p.mutex_3);\
  omp_init_lock(&p.w);\
  omp_init_lock(&p.r);\
} while (0)
#define ccrw2_clear(p) do {\
  omp_destroy_lock(&p.r);\
  omp_destroy_lock(&p.w);\
  omp_destroy_lock(&p.mutex_3);\
  omp_destroy_lock(&p.mutex_2);\
  omp_destroy_lock(&p.mutex_1);\
} while (0)

#else

/* BitChord modification, 2026-12-23: upstream makes these no-ops without OpenMP,
 * leaving the FFT tables unprotected although every stream in the process shares
 * them. BitChord resamples on several threads and does not use OpenMP, so the
 * lock is a POSIX one, usable from its static initialiser. */
#if defined _WIN32

/* BitChord modification, 2026-12-25: the same lock on Windows. Declared here
 * because <windows.h> brings macros that clash with names in this library. */
typedef struct { void * ptr; } ccrw2_t;
#define CCRW2_INITIALIZER {0}
__declspec(dllimport) void __stdcall AcquireSRWLockShared(ccrw2_t *);
__declspec(dllimport) void __stdcall ReleaseSRWLockShared(ccrw2_t *);
__declspec(dllimport) void __stdcall AcquireSRWLockExclusive(ccrw2_t *);
__declspec(dllimport) void __stdcall ReleaseSRWLockExclusive(ccrw2_t *);
#define ccrw2_become_reader(p) AcquireSRWLockShared(&p)
#define ccrw2_cease_reading(p) ReleaseSRWLockShared(&p)
#define ccrw2_become_writer(p) AcquireSRWLockExclusive(&p)
#define ccrw2_cease_writing(p) ReleaseSRWLockExclusive(&p)

#else

#include <pthread.h>

typedef pthread_rwlock_t ccrw2_t;
#define CCRW2_INITIALIZER PTHREAD_RWLOCK_INITIALIZER
#define ccrw2_become_reader(p) (void)pthread_rwlock_rdlock(&p)
#define ccrw2_cease_reading(p) (void)pthread_rwlock_unlock(&p)
#define ccrw2_become_writer(p) (void)pthread_rwlock_wrlock(&p)
#define ccrw2_cease_writing(p) (void)pthread_rwlock_unlock(&p)

#endif /* _WIN32 */

#define ccrw2_init(p) (void)(p)
#define ccrw2_clear(p) (void)(p)

#endif /* _OPENMP */

#endif
