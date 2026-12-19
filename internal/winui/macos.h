#ifndef SSHTUNNELMANAGER_MACOS_H
#define SSHTUNNELMANAGER_MACOS_H

#include <stdint.h>

int macHideOnClose(uintptr_t manager);
void macShutdown(uintptr_t manager);
void macRunURL(const char *url, int startMinimized, uintptr_t manager);
void macRequestQuit(void);

#endif
