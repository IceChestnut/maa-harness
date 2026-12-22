/* Minimal fake MaaCore dynamic library for the thin-FFI contract tests.
 * Symbols match the subset of AsstCaller.h (MaaCore v6.23.4) that
 * crates/maa-tool/src/maacore.rs loads. Behaviour is scripted and synchronous. */

#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

typedef void (*AsstApiCallback)(int32_t, const char *, void *);

typedef struct MockHandle {
    AsstApiCallback callback;
    void *custom_arg;
    int connected;
    int next_task_id;
    int slow;
    int refuse_start;
} MockHandle;

static char MOCK_VERSION[] = "mock-maacore-6.23.4";
static char MOCK_IMAGE[] = "mock-png-bytes";

static int g_last_instance_option_key = -1;
static char g_last_instance_option_value[64] = {0};
static int g_load_resource_calls = 0;
static int g_create_ex_calls = 0;
static int g_destroy_calls = 0;

int32_t mock_last_instance_option_key(void) { return g_last_instance_option_key; }
const char *mock_last_instance_option_value(void) { return g_last_instance_option_value; }
int32_t mock_load_resource_calls(void) { return g_load_resource_calls; }
int32_t mock_create_ex_calls(void) { return g_create_ex_calls; }
int32_t mock_destroy_calls(void) { return g_destroy_calls; }

uint8_t AsstSetUserDir(const char *path) { (void)path; return 1; }
uint8_t AsstLoadResource(const char *path) {
    g_load_resource_calls++;
    if (path != NULL && strstr(path, "fail") != NULL) return 0;
    return 1;
}
const char *AsstGetVersion(void) { return MOCK_VERSION; }

void *AsstCreateEx(AsstApiCallback callback, void *custom_arg) {
    g_create_ex_calls++;
    MockHandle *handle = (MockHandle *)calloc(1, sizeof(MockHandle));
    if (!handle) return NULL;
    handle->callback = callback;
    handle->custom_arg = custom_arg;
    handle->connected = 0;
    handle->next_task_id = 0;
    handle->slow = 0;
    handle->refuse_start = 0;
    return handle;
}

void AsstDestroy(void *handle) { g_destroy_calls++; free(handle); }

uint8_t AsstSetInstanceOption(void *handle, int32_t key, const char *value) {
    (void)handle;
    g_last_instance_option_key = key;
    snprintf(g_last_instance_option_value, sizeof(g_last_instance_option_value), "%s", value);
    return 1;
}

uint8_t AsstConnect(void *handle, const char *adb_path, const char *address, const char *config) {
    (void)adb_path; (void)config;
    if (address != NULL && strstr(address, "unreachable") != NULL) return 0;
    if (address != NULL && strstr(address, "timeout") != NULL) return 1;
    ((MockHandle *)handle)->connected = 1;
    return 1;
}

uint8_t AsstConnected(void *handle) { return (uint8_t)((MockHandle *)handle)->connected; }

int32_t AsstAppendTask(void *handle, const char *type, const char *params) {
    (void)params;
    MockHandle *h = (MockHandle *)handle;
    if (strstr(type, "Slow") != NULL) h->slow = 1;
    if (strstr(type, "RefuseStart") != NULL) h->refuse_start = 1;
    h->next_task_id += 1;
    return h->next_task_id;
}

static void emit(MockHandle *h, int32_t msg, int32_t task_id) {
    char buf[128];
    snprintf(buf, sizeof(buf), "{\"taskid\":%d,\"taskchain\":\"Fight\"}", task_id);
    h->callback(msg, buf, h->custom_arg);
}

uint8_t AsstStart(void *handle) {
    MockHandle *h = (MockHandle *)handle;
    if (h->refuse_start) return 0;
    if (h->slow) {
        emit(h, 10001, h->next_task_id);
        return 1;
    }
    for (int id = 1; id <= h->next_task_id; id++) {
        emit(h, 10001, id);
        emit(h, 10002, id);
    }
    h->callback(3, "{}", h->custom_arg);
    return 1;
}

uint8_t AsstStop(void *handle) {
    MockHandle *h = (MockHandle *)handle;
    emit(h, 10004, h->next_task_id > 0 ? h->next_task_id : 1);
    h->callback(3, "{}", h->custom_arg);
    return 1;
}

uint64_t AsstGetImage(void *handle, void *buff, uint64_t size) {
    (void)handle;
    uint64_t length = (uint64_t)strlen(MOCK_IMAGE);
    if (buff == NULL || size < length) return UINT64_MAX;
    memcpy(buff, MOCK_IMAGE, (size_t)length);
    return length;
}

int32_t AsstAsyncScreencap(void *handle, uint8_t block) {
    (void)block;
    ((MockHandle *)handle)->connected = 1;
    return 1;
}

uint64_t AsstGetNullSize(void) { return 0; }
