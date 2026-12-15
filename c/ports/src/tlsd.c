/* tlsd: Ferrox 21단계의 작은 HTTPS 앞단 서버.
 *
 * 443번 포트에서 TLS(HTTPS) 연결을 받아 풀고, 안의 내용은 그대로 127.0.0.1의 다른 포트(기본 8081,
 * busybox httpd "www" 서비스)로 넘겨요. 연결마다 fork해요. 암호 처리는 mbedTLS 3.6이 해요.
 *
 * 처음 켤 때 인증서가 없으면 ECDSA P-256 키와 자체 서명 인증서를 만들어 저장해요
 * (이름: localhost, ferrox, 127.0.0.1). 자체 서명이라 브라우저는 처음에 경고를 보여요.
 *
 *   tlsd [-p 443] [-b 8081] [-d /disk/etc/ssl]
 */
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#include "mbedtls/ctr_drbg.h"
#include "mbedtls/entropy.h"
#include "mbedtls/error.h"
#include "mbedtls/md.h"
#include "mbedtls/net_sockets.h"
#include "mbedtls/pk.h"
#include "mbedtls/ssl.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"

static mbedtls_entropy_context entropy;
static mbedtls_ctr_drbg_context drbg;

static void die(const char *what, int ret) {
    char buf[200];
    mbedtls_strerror(ret, buf, sizeof buf);
    fprintf(stderr, "tlsd: %s: %s (-0x%04x)\n", what, buf, (unsigned)-ret);
    exit(1);
}

static int write_file(const char *path, const unsigned char *data, size_t len, int mode) {
    char tmp[300];
    snprintf(tmp, sizeof tmp, "%s.new", path);
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC, mode);
    if (fd < 0) return -1;
    if (write(fd, data, len) != (ssize_t)len) { close(fd); return -1; }
    close(fd);
    chmod(tmp, mode);
    return rename(tmp, path);
}

/* 키와 인증서가 없으면 새로 만들어요. */
static void make_cert(const char *keyp, const char *crtp) {
    mbedtls_pk_context key;
    mbedtls_x509write_cert crt;
    unsigned char buf[4096];
    int ret;

    mbedtls_pk_init(&key);
    if ((ret = mbedtls_pk_setup(&key, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY))) != 0) die("pk_setup", ret);
    if ((ret = mbedtls_ecp_gen_key(MBEDTLS_ECP_DP_SECP256R1, mbedtls_pk_ec(key), mbedtls_ctr_drbg_random, &drbg)) != 0)
        die("ecp_gen_key", ret);

    mbedtls_x509write_crt_init(&crt);
    mbedtls_x509write_crt_set_version(&crt, MBEDTLS_X509_CRT_VERSION_3);
    mbedtls_x509write_crt_set_md_alg(&crt, MBEDTLS_MD_SHA256);
    mbedtls_x509write_crt_set_subject_key(&crt, &key);
    mbedtls_x509write_crt_set_issuer_key(&crt, &key);
    if ((ret = mbedtls_x509write_crt_set_subject_name(&crt, "CN=ferrox,O=Ferrox self-signed")) != 0) die("subject", ret);
    if ((ret = mbedtls_x509write_crt_set_issuer_name(&crt, "CN=ferrox,O=Ferrox self-signed")) != 0) die("issuer", ret);
    unsigned char serial[16];
    mbedtls_ctr_drbg_random(&drbg, serial, sizeof serial);
    serial[0] &= 0x7f;
    if ((ret = mbedtls_x509write_crt_set_serial_raw(&crt, serial, sizeof serial)) != 0) die("serial", ret);
    if ((ret = mbedtls_x509write_crt_set_validity(&crt, "20250101000000", "20451231235959")) != 0) die("validity", ret);
    /* 스스로 서명한 인증서라 CA로 표시해야 클라이언트가 이 파일 하나를 믿을 수 있어요. */
    mbedtls_x509write_crt_set_basic_constraints(&crt, 1, 0);
    mbedtls_x509write_crt_set_subject_key_identifier(&crt);
    mbedtls_x509write_crt_set_authority_key_identifier(&crt);
    mbedtls_x509write_crt_set_key_usage(&crt, MBEDTLS_X509_KU_DIGITAL_SIGNATURE | MBEDTLS_X509_KU_KEY_CERT_SIGN);

    static const char *dns[] = { "localhost", "ferrox" };
    static unsigned char ip[4] = { 127, 0, 0, 1 };
    mbedtls_x509_san_list san[3];
    memset(san, 0, sizeof san);
    for (int i = 0; i < 2; i++) {
        san[i].node.type = MBEDTLS_X509_SAN_DNS_NAME;
        san[i].node.san.unstructured_name.p = (unsigned char *)dns[i];
        san[i].node.san.unstructured_name.len = strlen(dns[i]);
        san[i].next = &san[i + 1];
    }
    san[2].node.type = MBEDTLS_X509_SAN_IP_ADDRESS;
    san[2].node.san.unstructured_name.p = ip;
    san[2].node.san.unstructured_name.len = 4;
    san[2].next = NULL;
    if ((ret = mbedtls_x509write_crt_set_subject_alternative_name(&crt, san)) != 0) die("san", ret);

    if ((ret = mbedtls_x509write_crt_pem(&crt, buf, sizeof buf, mbedtls_ctr_drbg_random, &drbg)) != 0) die("crt_pem", ret);
    if (write_file(crtp, buf, strlen((char *)buf), 0644) != 0) { perror(crtp); exit(1); }
    if ((ret = mbedtls_pk_write_key_pem(&key, buf, sizeof buf)) != 0) die("key_pem", ret);
    if (write_file(keyp, buf, strlen((char *)buf), 0600) != 0) { perror(keyp); exit(1); }
    mbedtls_platform_zeroize(buf, sizeof buf);
    mbedtls_x509write_crt_free(&crt);
    mbedtls_pk_free(&key);
    printf("tlsd: 새 자체 서명 인증서를 만들었어요: %s\n", crtp);
}

static void fingerprint(const mbedtls_x509_crt *c) {
    unsigned char h[32];
    mbedtls_md(mbedtls_md_info_from_type(MBEDTLS_MD_SHA256), c->raw.p, c->raw.len, h);
    printf("tlsd: 인증서 SHA256 지문 ");
    for (int i = 0; i < 32; i++) printf("%02X%s", h[i], i < 31 ? ":" : "\n");
}

static void reap(int sig) {
    (void)sig;
    int e = errno;
    while (waitpid(-1, NULL, WNOHANG) > 0) {}
    errno = e;
}

/* 한 연결: TLS를 풀고 뒤쪽 서버와 바이트를 주고받아요. */
static int serve(mbedtls_ssl_config *conf, mbedtls_net_context *client, const char *backend) {
    mbedtls_ssl_context ssl;
    mbedtls_net_context back;
    unsigned char buf[16384];
    int ret;

    mbedtls_ssl_init(&ssl);
    mbedtls_net_init(&back);
    if ((ret = mbedtls_ssl_setup(&ssl, conf)) != 0) return 1;
    mbedtls_ssl_set_bio(&ssl, client, mbedtls_net_send, mbedtls_net_recv, NULL);
    while ((ret = mbedtls_ssl_handshake(&ssl)) != 0) {
        if (ret != MBEDTLS_ERR_SSL_WANT_READ && ret != MBEDTLS_ERR_SSL_WANT_WRITE) {
            char e[120];
            mbedtls_strerror(ret, e, sizeof e);
            fprintf(stderr, "tlsd: 핸드셰이크 실패: %s\n", e);
            return 1;
        }
    }
    if ((ret = mbedtls_net_connect(&back, "127.0.0.1", backend, MBEDTLS_NET_PROTO_TCP)) != 0) {
        static const char msg[] = "HTTP/1.0 502 Bad Gateway\r\nContent-Type: text/plain\r\n\r\ntlsd: backend is down\n";
        mbedtls_ssl_write(&ssl, (const unsigned char *)msg, sizeof msg - 1);
        mbedtls_ssl_close_notify(&ssl);
        return 1;
    }
    int open_in = 1;
    for (;;) {
        /* mbedTLS 안에 이미 풀어 둔 바이트가 있으면 poll을 기다리지 않아요. */
        if (open_in && mbedtls_ssl_get_bytes_avail(&ssl) == 0) {
            struct pollfd p[2] = { { client->fd, POLLIN, 0 }, { back.fd, POLLIN, 0 } };
            if (poll(p, 2, 120000) <= 0) break;
            if (p[1].revents & (POLLIN | POLLHUP | POLLERR)) goto from_back;
            if (!(p[0].revents & (POLLIN | POLLHUP | POLLERR))) continue;
        } else if (!open_in) {
            goto from_back;
        }
        ret = mbedtls_ssl_read(&ssl, buf, sizeof buf);
        if (ret == MBEDTLS_ERR_SSL_WANT_READ || ret == MBEDTLS_ERR_SSL_WANT_WRITE) continue;
        if (ret <= 0) { open_in = 0; shutdown(back.fd, SHUT_WR); continue; }
        for (int off = 0; off < ret;) {
            int n = mbedtls_net_send(&back, buf + off, ret - off);
            if (n <= 0) goto done;
            off += n;
        }
        continue;
    from_back:
        ret = mbedtls_net_recv(&back, buf, sizeof buf);
        if (ret <= 0) break;
        for (int off = 0; off < ret;) {
            int n = mbedtls_ssl_write(&ssl, buf + off, ret - off);
            if (n == MBEDTLS_ERR_SSL_WANT_WRITE) continue;
            if (n <= 0) goto done;
            off += n;
        }
    }
    mbedtls_ssl_close_notify(&ssl);
done:
    mbedtls_net_free(&back);
    mbedtls_ssl_free(&ssl);
    return 0;
}

int main(int argc, char **argv) {
    const char *port = "443", *backend = "8081", *dir = "/disk/etc/ssl";
    int o, ret;
    while ((o = getopt(argc, argv, "p:b:d:")) != -1) {
        if (o == 'p') port = optarg;
        else if (o == 'b') backend = optarg;
        else if (o == 'd') dir = optarg;
        else { fprintf(stderr, "사용법: tlsd [-p 443] [-b 8081] [-d /disk/etc/ssl]\n"); return 2; }
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (psa_crypto_init() != PSA_SUCCESS) { fprintf(stderr, "tlsd: psa_crypto_init 실패\n"); return 1; }
    mbedtls_entropy_init(&entropy);
    mbedtls_ctr_drbg_init(&drbg);
    if ((ret = mbedtls_ctr_drbg_seed(&drbg, mbedtls_entropy_func, &entropy, (const unsigned char *)"tlsd", 4)) != 0)
        die("drbg_seed", ret);

    char keyp[256], crtp[256];
    mkdir(dir, 0755);
    snprintf(keyp, sizeof keyp, "%s/ferrox.key", dir);
    snprintf(crtp, sizeof crtp, "%s/ferrox.crt", dir);
    if (access(keyp, R_OK) != 0 || access(crtp, R_OK) != 0) make_cert(keyp, crtp);

    mbedtls_x509_crt crt;
    mbedtls_pk_context key;
    mbedtls_x509_crt_init(&crt);
    mbedtls_pk_init(&key);
    if ((ret = mbedtls_x509_crt_parse_file(&crt, crtp)) != 0) die(crtp, ret);
    if ((ret = mbedtls_pk_parse_keyfile(&key, keyp, NULL, mbedtls_ctr_drbg_random, &drbg)) != 0) die(keyp, ret);
    fingerprint(&crt);

    mbedtls_ssl_config conf;
    mbedtls_ssl_config_init(&conf);
    if ((ret = mbedtls_ssl_config_defaults(&conf, MBEDTLS_SSL_IS_SERVER, MBEDTLS_SSL_TRANSPORT_STREAM,
                                           MBEDTLS_SSL_PRESET_DEFAULT)) != 0) die("config", ret);
    mbedtls_ssl_conf_rng(&conf, mbedtls_ctr_drbg_random, &drbg);
    mbedtls_ssl_conf_min_tls_version(&conf, MBEDTLS_SSL_VERSION_TLS1_2);
    if ((ret = mbedtls_ssl_conf_own_cert(&conf, &crt, &key)) != 0) die("own_cert", ret);

    mbedtls_net_context listen_fd, client;
    mbedtls_net_init(&listen_fd);
    if ((ret = mbedtls_net_bind(&listen_fd, "0.0.0.0", port, MBEDTLS_NET_PROTO_TCP)) != 0) die("bind", ret);
    signal(SIGCHLD, reap);
    signal(SIGPIPE, SIG_IGN);
    printf("tlsd: https 포트 %s -> 127.0.0.1:%s\n", port, backend);
    for (;;) {
        mbedtls_net_init(&client);
        ret = mbedtls_net_accept(&listen_fd, &client, NULL, 0, NULL);
        if (ret != 0) continue;
        pid_t pid = fork();
        if (pid == 0) {
            close(listen_fd.fd); /* mbedtls_net_free는 shutdown까지 해서 부모의 듣기 소켓도 닫혀요. */
            /* 자식마다 난수 상태를 다시 섞어서 부모와 같은 수를 쓰지 않게 해요. */
            mbedtls_ctr_drbg_reseed(&drbg, (const unsigned char *)"child", 5);
            _exit(serve(&conf, &client, backend));
        }
        close(client.fd); /* 부모는 shutdown 없이 닫기만 해요(자식이 쓰는 중이에요). */
    }
}
