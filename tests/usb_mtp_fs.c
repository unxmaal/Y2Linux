/* SPDX-License-Identifier: GPL-3.0-or-later */
#define _GNU_SOURCE
#define _LARGEFILE64_SOURCE
#define _FILE_OFFSET_BITS 64
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/wait.h>
#include <unistd.h>
static int write_fault, sync_fault, space_fault;
static ssize_t test_write(int fd, const void *data, size_t size)
{
    if (write_fault == 1) { write_fault=3; errno=EINTR; return -1; }
    if (write_fault == 2) { errno=ENOSPC; return -1; }
    return write(fd, data, write_fault == 3 && size > 1 ? size/2 : size);
}
static int test_sync(int fd) { if (sync_fault) { errno=EIO; return -1; } return fsync(fd); }
static int test_space(int fd, struct statvfs *info)
{
    int result=fstatvfs(fd, info);
    if (!result && space_fault) info->f_bavail=0;
    return result;
}
/* The owner of what is new: never changed here, only written down. */
static int owner_fault, owners;
static const char *owner_name; /* the final name of the upload that is running */
static struct stat64 owned;
__attribute__((unused)) static int test_owner(int fd, uid_t uid, gid_t gid)
{
    owners++;
    assert(uid == 991 && gid == 991);
    assert(!fstat64(fd, &owned));
    assert(fcntl(fd, F_GETFL) & O_NOFOLLOW);
    assert(!owner_name || access(owner_name, F_OK));
    if (owner_fault) { errno=owner_fault; return -1; }
    return 0;
}
/* A folder that is another one's link by the time it is opened. */
static const char *swap_name, *swap_target;
static int test_mkdirat(int fd, const char *name, mode_t mode)
{
    int result=mkdirat(fd, name, mode);
    if (!result && swap_name) assert(!rmdir(swap_name) && !symlink(swap_target, swap_name));
    return result;
}
#define write test_write
#define fchown test_owner
#define mkdirat test_mkdirat
#define fsync test_sync
#define fstatvfs test_space
#include "../tools/usb/mtp-safe.c"
#undef write
#undef fchown
#undef mkdirat
#undef fsync
#undef fstatvfs
static unsigned entries(const char *path)
{
    DIR *dir=opendir(path); assert(dir);
    unsigned count=0;
    for (struct dirent *e; (e=readdir(dir));) count += strcmp(e->d_name,".") && strcmp(e->d_name,"..");
    closedir(dir);
    return count;
}
static void is_owned(const char *path, mode_t mode)
{
    struct stat64 st;
    assert(!lstat64(path,&st));
    assert(owners == 1 && "no owner is set");
    assert(st.st_ino == owned.st_ino && st.st_dev == owned.st_dev && (st.st_mode & 07777) == mode);
    owners=0;
}
static void the_players_files(const char *media)
{
    char top[4096], song[4096+16], album[4096+16], copy[4096+16], target[4096+16];
    snprintf(top,sizeof top,"%s/owners",media); assert(!mkdir(top,0700));
    snprintf(song,sizeof song,"%s/song.flac",top);
    snprintf(album,sizeof album,"%s/album",top);
    snprintf(copy,sizeof copy,"%s/copy.flac",top);
    snprintf(target,sizeof target,"%s/target",top);
    /* An upload is the player's before it has its name, a folder as soon as it is there. */
    owners=0; owner_name=song;
    struct y2_upload *u=y2_upload_begin(song,6); assert(u);
    assert(!y2_upload_write(u,"abcdef",6) && !y2_upload_finish(u));
    is_owned(song,0600);
    owner_name=NULL;
    assert(!y2_mkdir(album,0700)); is_owned(album,0700);
    struct timespec times[2]={{1600000000,5},{1600000000,5}};
    assert(!utimensat(AT_FDCWD,song,times,0));
    owner_name=copy; assert(!y2_copy_file(song,copy)); is_owned(copy,0600);
    struct stat64 st; assert(!stat64(copy,&st) && st.st_mtim.tv_sec == 1600000000);
    /* What is there already keeps its owner. */
    owner_name=NULL;
    assert(y2_mkdir(album,0700)<0 && errno == EEXIST && !access(album,F_OK));
    assert(!y2_upload_begin(song,6) && !owners);
    assert(!y2_remove(album) && !y2_remove(copy) && !y2_remove(song));
    /* A card without owners, or a namespace without the player, takes the files all the same. */
    int passed[]={EPERM,EINVAL};
    for(unsigned i=0;i<2;i++) {
        owner_fault=passed[i];
        u=y2_upload_begin(song,6); assert(u);
        assert(!y2_upload_write(u,"abcdef",6) && !y2_upload_finish(u)); is_owned(song,0600);
        assert(!y2_mkdir(album,0700)); is_owned(album,0700);
        assert(!y2_remove(album) && !y2_remove(song));
    }
    /* Any other error ends it, and nothing is left. */
    owner_fault=EIO;
    assert(!y2_upload_begin(song,6) && errno == EIO && owners == 1 && !entries(top));
    assert(y2_mkdir(album,0700)<0 && errno == EIO && owners == 2 && !entries(top));
    owner_fault=0; owners=0;
    /* A link that took the new folder's place is not followed. */
    assert(!mkdir(target,0700)); swap_name=album; swap_target=target;
    assert(y2_mkdir(album,0700)<0 && !owners);
    swap_name=NULL;
    assert(!lstat64(album,&st) && S_ISLNK(st.st_mode) && !access(target,F_OK));
    assert(!unlink(album) && !rmdir(target) && !rmdir(top));
}
static void leftovers_go(const char *media)
{
    char top[4096], song[4096+16], mine[4096+32], live[4096+100];
    snprintf(top,sizeof top,"%s/left",media); assert(!y2_mkdir(top,0700));
    snprintf(song,sizeof song,"%s/song.flac",top);
    snprintf(mine,sizeof mine,"%s/.y2-mtp-notes.txt",top);
    int fd=open(mine,O_CREAT|O_EXCL|O_WRONLY,0600); assert(fd>=0); close(fd);
    /* A responder that dies in the middle of a copy. */
    pid_t child=fork(); assert(child>=0);
    if(!child) {
        struct y2_upload *u=y2_upload_begin(song,6);
        _exit(u && !y2_upload_write(u,"ab",2) ? 0 : 1);
    }
    int status; assert(waitpid(child,&status,0)==child && WIFEXITED(status) && !WEXITSTATUS(status));
    assert(entries(top)==2);
    struct y2_upload *u=y2_upload_begin(song,6); assert(u);
    snprintf(live,sizeof live,"%s/%s",top,u->temporary);
    DIR *dir=y2_opendir(top); assert(dir);
    unsigned seen=0;
    for(struct dirent *e;(e=readdir(dir));) seen += e->d_name[0]!='.' || e->d_name[1]=='y';
    closedir(dir);
    assert(entries(top)==2 && "the dead copy's file is still there");
    assert(seen==2 && !access(live,F_OK) && !access(mine,F_OK));
    assert(!y2_upload_write(u,"abcdef",6) && !y2_upload_finish(u) && !access(song,F_OK));
    assert(!unlink(mine) && !y2_remove(song) && !y2_remove(top));
}
int main(int argc, char **argv)
{
    assert(argc == 2);
    char path[4096], other[4096], outside[4096], eventfile[4096];
    snprintf(eventfile,sizeof eventfile,"%s/events.json",argv[1]);
    assert(!y2_fs_init(argv[1], NULL, eventfile));
    snprintf(path,sizeof path,"%s/song.flac",argv[1]);
    struct y2_upload *u=y2_upload_begin(path,6); assert(u);
    assert(access(path,F_OK));
    write_fault=1; assert(!y2_upload_write(u,"abcdef",6)); write_fault=0;
    assert(!y2_upload_finish(u));
    int fd=y2_open(path,O_RDONLY,0); assert(fd>=0);
    char bytes[7]={0}; assert(read(fd,bytes,6)==6 && !strcmp(bytes,"abcdef")); close(fd);
    assert(!y2_upload_begin(path,6)); /* no overwrite of existing music */
    assert(y2_open(path,O_TRUNC|O_WRONLY,0)<0);
    snprintf(other,sizeof other,"%s/partial.mp3",argv[1]);
    u=y2_upload_begin(other,6); assert(u); assert(!y2_upload_write(u,"ab",2));
    assert(y2_upload_finish(u)<0 && access(other,F_OK));
    u=y2_upload_begin(other,6); assert(u); write_fault=2;
    assert(y2_upload_write(u,"abcdef",6)<0); write_fault=0; y2_upload_abort(u);
    assert(access(other,F_OK));
    u=y2_upload_begin(other,6); assert(u); assert(!y2_upload_write(u,"abcdef",6)); sync_fault=1;
    assert(y2_upload_finish(u)<0); sync_fault=0; assert(access(other,F_OK));
    space_fault=1; assert(!y2_upload_begin(other,6)); space_fault=0;
    fd=open(eventfile,O_RDONLY); assert(fd>=0); char eventdata[384]={0};
    assert(read(fd,eventdata,sizeof eventdata-1)>0); close(fd);
    assert(strstr(eventdata,"\"error\":28") && strstr(eventdata,"\"active\":false"));
    assert(strstr(eventdata,"\"last_operation\":\"create\"") && strstr(eventdata,"\"last_error\":28"));
    snprintf(path,sizeof path,"%s/one-MiB.flac",argv[1]);
    u=y2_upload_begin(path,1024*1024); assert(u); char block[65536]; memset(block,'a',sizeof block);
    for(unsigned i=0;i<16;i++) assert(!y2_upload_write(u,block,sizeof block));
    assert(!y2_upload_finish(u));

    /* The next good copy clears "error"; what failed stays readable, with how often. */
    fd=open(eventfile,O_RDONLY); assert(fd>=0); memset(eventdata,0,sizeof eventdata);
    assert(read(fd,eventdata,sizeof eventdata-1)>0); close(fd);
    assert(strstr(eventdata,"\"error\":0,") && strstr(eventdata,"\"last_operation\":\"create\""));
    assert(strstr(eventdata,"\"last_error\":28") && !strstr(eventdata,"\"errors\":0,") && !strstr(eventdata,argv[1]));

    /* Replacing the path cannot overwrite a racing writer. */
    u=y2_upload_begin(other,6); assert(u); assert(!y2_upload_write(u,"abcdef",6));
    fd=open(other,O_CREAT|O_EXCL|O_WRONLY,0600); assert(fd>=0); close(fd);
    assert(y2_upload_finish(u)<0);
    snprintf(outside,sizeof outside,"%s/../protected",argv[1]);
    assert(!y2_upload_begin(outside,6));
    snprintf(other,sizeof other,"%s/link",argv[1]); assert(!symlink("/etc",other));
    snprintf(outside,sizeof outside,"%s/link/passwd",argv[1]); assert(y2_open(outside,O_RDONLY,0)<0);
    snprintf(outside,sizeof outside,"%s-other/song",argv[1]); assert(y2_open(outside,O_RDONLY,0)<0);
    snprintf(outside,sizeof outside,"%s/fifo",argv[1]); assert(!mkfifo(outside,0600)); assert(y2_open(outside,O_RDONLY,0)<0);
    /* Directory operations obey the same parent pins and fsync contract. */
    snprintf(other,sizeof other,"%s/album",argv[1]); assert(!y2_mkdir(other,0700));
    snprintf(outside,sizeof outside,"%s/renamed",argv[1]); assert(!y2_rename(other,outside));
    assert(!y2_remove(outside));
    /* Unknown (>=4 GiB MTP size sentinel) has 64-bit streamed accounting. */
    snprintf(other,sizeof other,"%s/large.flac",argv[1]);
    u=y2_upload_begin(other,UINT32_MAX); assert(u); assert(!y2_upload_write(u,"abcdef",6)); assert(!y2_upload_finish(u));
    /* 100 completed small files; metadata fsync and content verification. */
    for(unsigned i=0;i<100;i++) {
        snprintf(other,sizeof other,"%s/%u.mp3",argv[1],i);
        u=y2_upload_begin(other,6); assert(u); assert(!y2_upload_write(u,"abcdef",6)); assert(!y2_upload_finish(u));
    }
    the_players_files(argv[1]);
    leftovers_go(argv[1]);
    puts("PASS atomic writes, short/EINTR/ENOSPC/fsync failure, cancellation, race, traversal, symlink, special file, owner, 64-bit streaming, small files");
}
