/*
 * RFC-0132, phase-478 I53 amendment (A7) -- the CAN frame driver's `udp`
 * backend over loopback, no privileges: the program plays the gateway on
 * 127.0.0.1:<base> and the image binds <base>+1 (the image's local_port set
 * apart from port, as on one host it must be). Checks the A3 wire bytes of a
 * classic and an FD frame, receive, the source filter, the malformed and
 * unknown-version drops and their counters, a sequence gap, a recv with
 * timeout 0 that does not block and one that waits its timeout,
 * SEND_WAIT_TX -> ENOTSUP, an FD send on a classic handle -> ENOFD, a busy
 * local port -> ENODEV and a closed handle -> ENOTOPEN.
 *
 * Built and run by scripts/test/can-frame-udp.sh (`just linux
 * test-can-frames-udp`): `can-frame-udp <base port>`.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <arpa/inet.h>
#include <sys/socket.h>
#include <unistd.h>
#include <time.h>
#include "nros/platform_can.h"
#include "nros_board_can_image.h"
int nros_can_udp_counters(const nros_platform_can_t *, uint32_t[4], uint32_t *);
uint64_t nros_platform_clock_ns(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return (uint64_t)t.tv_sec*1000000000ull+t.tv_nsec;}
#define CHECK(c) do{ if(!(c)){printf("FAIL %s:%d %s\n",__FILE__,__LINE__,#c);return 1;} }while(0)
static int gw(int port){int fd=socket(AF_INET,SOCK_DGRAM,0);struct sockaddr_in a={0};a.sin_family=AF_INET;a.sin_port=htons(port);a.sin_addr.s_addr=htonl(INADDR_LOOPBACK);bind(fd,(void*)&a,sizeof a);return fd;}
int main(int argc, char **argv){
  int base = argc > 1 ? atoi(argv[1]) : 47001;
  char spec[32]; snprintf(spec, sizeof spec, "127.0.0.1:%d/%d", base, base + 1);
  nros_platform_can_t c; nros_platform_can_frame_t f={0}, r;
  CHECK(nros_platform_can_open(&c,NULL,0)==NROS_PLATFORM_CAN_ENODEV);
  CHECK(nros_board_can_set_image_device(spec,strlen(spec))==0);
  int g=gw(base);
  CHECK(nros_platform_can_open(&c,NULL,1)==0);
  CHECK(nros_platform_can_fd_active(&c)==1);
  f.id=0x123; f.len=8; for(int i=0;i<8;i++) f.data[i]=i;
  CHECK(nros_platform_can_send(&c,&f,1000)==0);
  uint8_t b[100]; struct sockaddr_in from; socklen_t fl=sizeof from;
  int n=recvfrom(g,b,sizeof b,0,(void*)&from,&fl);
  CHECK(n==22 && b[0]=='N'&&b[1]=='C'&&b[2]==1&&b[4]==0&&b[8]==0x23&&b[9]==1&&b[13]==8&&b[14+7]==7);
  CHECK(ntohs(from.sin_port)==base + 1);
  f.flags=NROS_PLATFORM_CAN_FLAG_FD|NROS_PLATFORM_CAN_FLAG_BRS; f.len=64;
  CHECK(nros_platform_can_send(&c,&f,1000)==0);
  n=recvfrom(g,b,sizeof b,0,NULL,NULL); CHECK(n==78 && b[4]==1 && b[12]==6);
  f.flags=NROS_PLATFORM_CAN_SEND_WAIT_TX; f.len=1; CHECK(nros_platform_can_send(&c,&f,0)==NROS_PLATFORM_CAN_ENOTSUP);
  /* recv timeout 0 with nothing queued */
  CHECK(nros_platform_can_recv(&c,&r,0)==NROS_PLATFORM_CAN_EAGAIN);
  /* gateway -> image */
  struct sockaddr_in img={0}; img.sin_family=AF_INET; img.sin_port=htons(base + 1); img.sin_addr.s_addr=htonl(INADDR_LOOPBACK);
  uint8_t d[22]={'N','C',1,0, 5,0, 0,0, 0x45,0x03,0,0, 0, 8, 1,2,3,4,5,6,7,8};
  sendto(g,d,22,MSG_NOSIGNAL,(void*)&img,sizeof img);
  CHECK(nros_platform_can_recv(&c,&r,100000)==0 && r.id==0x345 && r.len==8 && r.data[7]==8);
  /* wrong source */
  int other=gw(base + 2); sendto(other,d,22,MSG_NOSIGNAL,(void*)&img,sizeof img);
  /* malformed: bad length */
  sendto(g,d,21,MSG_NOSIGNAL,(void*)&img,sizeof img);
  /* bad version */
  uint8_t v[22]; memcpy(v,d,22); v[2]=2; sendto(g,v,22,MSG_NOSIGNAL,(void*)&img,sizeof img);
  /* seq gap: seq 9 */
  d[4]=9; sendto(g,d,22,MSG_NOSIGNAL,(void*)&img,sizeof img);
  CHECK(nros_platform_can_recv(&c,&r,100000)==0);
  uint32_t dr[4], gaps; CHECK(nros_can_udp_counters(&c,dr,&gaps)==0);
  printf("drops source=%u malformed=%u version=%u refused=%u gaps=%u\n",dr[0],dr[1],dr[2],dr[3],gaps);
  CHECK(dr[0]==1&&dr[1]==1&&dr[2]==1&&gaps==1);
  /* timeout waits ~50ms */
  uint64_t t0=nros_platform_clock_ns(); CHECK(nros_platform_can_recv(&c,&r,50000)==NROS_PLATFORM_CAN_EAGAIN);
  uint64_t dt=(nros_platform_clock_ns()-t0)/1000000; CHECK(dt>=45 && dt<500);
  /* classic handle refuses FD send */
  nros_platform_can_close(&c); CHECK(nros_platform_can_open(&c,NULL,0)==0);
  f.flags=NROS_PLATFORM_CAN_FLAG_FD; f.len=12; CHECK(nros_platform_can_send(&c,&f,0)==NROS_PLATFORM_CAN_ENOFD);
  /* local port in use */
  nros_platform_can_t c2; CHECK(nros_platform_can_open(&c2,NULL,0)==NROS_PLATFORM_CAN_ENODEV);
  nros_platform_can_close(&c); CHECK(nros_platform_can_send(&c,&f,0)==NROS_PLATFORM_CAN_ENOTOPEN);
  printf("ALL OK\n"); return 0;}
