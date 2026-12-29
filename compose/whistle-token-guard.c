#define _POSIX_C_SOURCE 200809L
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

#ifndef WHISTLE_BIN
#define WHISTLE_BIN "/collie-whistle"
#endif

int main(void) {
    const char *token = getenv("WHISTLE_TOKEN");
    const char *token_file = getenv("WHISTLE_TOKEN_FILE");
    int has_token = (token != NULL && token[0] != '\0');
    int has_token_file = (token_file != NULL && token_file[0] != '\0');

    if (!has_token && !has_token_file) {
        fputs("collie-pack: WHISTLE_TOKEN is required (set WHISTLE_TOKEN or WHISTLE_TOKEN_FILE)\n", stderr);
        return 2;
    }
    if (has_token && token_file != NULL) {
        fputs("collie-pack: cannot set both WHISTLE_TOKEN and WHISTLE_TOKEN_FILE\n", stderr);
        return 2;
    }
    if (has_token_file && !has_token && token != NULL) {
        if (unsetenv("WHISTLE_TOKEN") != 0) {
            perror("collie-pack: cannot clear empty WHISTLE_TOKEN");
            return 127;
        }
    }
    execl(WHISTLE_BIN, "collie-whistle", (char *)NULL);
    perror("collie-pack: cannot start collie-whistle");
    return 127;
}
