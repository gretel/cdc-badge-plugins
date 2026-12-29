/**
 * \file plugin.c
 * \brief C plugin template - minimal lifecycle skeleton.
 */

#include "host_api.h"
#include "plugin_lifecycle.h"

/* CMakeLists.txt sets PLUGIN_API_* from host_api_level_min in meta.json. */
uint16_t plugin_required_api_major(void) { return PLUGIN_API_MAJOR; }
uint16_t plugin_required_api_minor(void) { return PLUGIN_API_MINOR; }
uint16_t plugin_required_api_patch(void) { return PLUGIN_API_PATCH; }

int plugin_init  (void) { return 0; }
int plugin_deinit(void) { return 0; }
int plugin_on_exit(void) { return 0; }

int plugin_on_enter(void) {
    host_ui_push_toast("Hello from C!", UI_ICON_SUCCESS, 1500);
    return 0;
}
