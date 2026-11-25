#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int main(void) {
    const char *token = getenv("WHISTLE_TOKEN");
    if (token == NULL || token[0] == '\0') {
        fputs("collie-pack: WHISTLE_TOKEN is required\n", stderr);
        return 2;
    }
    execl("/collie-whistle", "collie-whistle", (char *)NULL);
    perror("collie-pack: cannot start collie-whistle");
    return 127;
}
