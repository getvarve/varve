/*
 * C interface of Varve's services (crates/ffi), used by the native apps.
 *
 * Methods by name, JSON in and out. Method names and request keys are the
 * Tauri command names and their camelCase arguments; crates/ffi/src/api.rs
 * lists the methods (METHODS) and crates/ffi/src/ported.rs what is not
 * ported yet. An answer is {"ok": ...} or {"error": {"kind": ..., ...}}.
 */

#ifndef VARVE_H
#define VARVE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Gets the answer of a call. `answer` is valid only during the callback:
 * copy it. Called exactly once per varve_call, on a thread of the core (or
 * on the calling thread for a call refused at once).
 */
typedef void (*VarveDone)(void *context, const char *answer);

/*
 * Gets an event: {"event": name, "payload": ...}. `event` is valid only
 * during the callback. Called on threads of the core.
 */
typedef void (*VarveEvent)(void *context, const char *event);

/*
 * Starts the core, once per process. `config` is JSON:
 * {"appVersion": "0.5.0", "dataDir": "/path", "memorySecrets": false};
 * dataDir (default: VARVE_DATA_DIR, else ~/Library/Application Support/Varve)
 * and memorySecrets are optional. Returns {"ok": null} or {"error": ...};
 * free it with varve_free. Opens app.db: call it off the main thread.
 */
char *varve_init(const char *config);

/*
 * Starts `method` with the JSON `request` and returns its call id, or 0
 * when the call was refused at once (`done` has then already run). `context`
 * is passed to `done` as it is and must stay valid until `done` ran.
 */
uint64_t varve_call(const char *method, const char *request, VarveDone done, void *context);

/* Cancels a call; it then answers {"error": {"kind": "cancelled"}}. Unknown ids are ignored. */
void varve_cancel(uint64_t id);

/*
 * Sets where events go, replacing the earlier handler; NULL removes it.
 * `context` must stay valid until the handler is replaced or removed.
 */
void varve_set_event_handler(VarveEvent handler, void *context);

/* Forgets cached secrets and TLS keys; call it when the app quits. */
void varve_shutdown(void);

/* Frees text returned by varve_init. NULL is ignored. */
void varve_free(char *text);

#ifdef __cplusplus
}
#endif

#endif /* VARVE_H */
