<p align="center">
  <img src="docs/assets/banner.svg" alt="Ferrox: un sistema operativo de servidor pequeño y seguro, hecho en Rust" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <b>Español</b>
</p>

<p align="center">
  <img alt="Escrito en Rust" src="https://img.shields.io/badge/written%20in-Rust-b7410e?logo=rust&logoColor=white">
  <img alt="x86_64" src="https://img.shields.io/badge/arch-x86__64-555">
  <img alt="Arranca con UEFI y BIOS" src="https://img.shields.io/badge/boot-UEFI%20%7C%20BIOS%20%7C%20PVH-2f6fb0">
  <img alt="882 pruebas automáticas" src="https://img.shields.io/badge/tests-882%20automated-2ea44f">
  <a href="LICENSE"><img alt="Licencia MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Estado: experimental" src="https://img.shields.io/badge/status-experimental-orange">
</p>

**Ferrox** es un sistema operativo x86_64 escrito desde cero en Rust. Empezó como un cargador de arranque que imprimía una sola línea de texto y fue creciendo, etapa por etapa, hasta convertirse en un núcleo multinúcleo que ejecuta programas de Linux sin modificarlos, sirve páginas web, reinicia los servicios que fallan e instala solo paquetes firmados. Desde la etapa 20 te recibe como un Linux: una pantalla de inicio de sesión, GNU bash de verdad, `sudo` y `su`, `nano` y `man`, además de las unas 400 órdenes de BusyBox de siempre, como `ls -al`, `vi`, `top`, `grep`, `tar` y `ping`. Desde la etapa 21 también puedes entrar por `ssh` desde tu propio ordenador, copiar archivos con `scp` y `sftp` y servir páginas por HTTPS; `curl` comprueba los certificados con OpenSSL. Desde la etapa 22 un gestor de máquinas virtuales también puede arrancar el núcleo directamente, sin firmware ni cargador de arranque (PVH, como arranca Firecracker a sus invitados), y el núcleo informa de su propio tiempo de arranque. Desde la etapa 23 también funciona con los pocos dispositivos de una microVM al estilo de Firecracker: red virtio-mmio, una consola serie en la que puedes iniciar sesión, y la dirección IP, la hora y los dispositivos tomados de la línea de órdenes del núcleo. Desde la etapa 24 `/disk` también puede estar en un disco virtio-blk, el único tipo de disco que ofrece Firecracker. Desde la etapa 25 también arranca en máquinas sin el chip temporizador del PC ni el viejo controlador de interrupciones (sin PIT ni PIC), como Cloud Hypervisor: funciona con el I/O APIC y el temporizador del APIC local y se apaga mediante ACPI de hardware reducido. Desde la etapa 26 también funcionan los programas enlazados dinámicamente: el núcleo carga el cargador de musl `/lib/ld-musl-x86_64.so.1`, que enlaza las bibliotecas compartidas de `/lib`, `dlopen` incluido. Desde la etapa 27 también funcionan las dos herramientas que más usan los agentes después de bash: git 2.43 y Python 3.12 (con sqlite3, ctypes, asyncio y multiprocessing), sobre memoria compartida de verdad (`mmap` con `MAP_SHARED`). Desde la etapa 28 `ls`, `cp`, `sort`, `date`, `df` y unas noventa órdenes más son GNU coreutils 9.7, con las mismas opciones que en Linux, y los programas con bucle de eventos tienen `eventfd`. Desde la etapa 29 el reloj sigue al anfitrión: con `ferrox.ntp=` en la línea de órdenes del núcleo se ajusta por NTP al arrancar, con mucho menos de un segundo de diferencia, y `ntpd` lo mantiene; en KVM el núcleo lee la hora del anfitrión de kvmclock. Desde la etapa 30 el núcleo lleva un registro de auditoría que nadie dentro de la VM puede apagar: cada programa iniciado, cada archivo cambiado y cada conexión de red, una línea JSON por evento con quién lo hizo y el resultado, legible en `/proc/audit` y enviada fuera de la VM por un segundo puerto serie en el momento. Desde la etapa 31 TLS funciona más allá de curl: Python tiene `ssl` con OpenSSL 3.5, git clona por https, `pip` instala paquetes de Python puro desde un índice https y la orden `openssl` crea claves y certificados. Desde la etapa 32 el sistema de archivos raíz puede ser una imagen de disco, así que lo que un agente instala o cambia en `/` sigue ahí tras reiniciar, y root puede hacer `mount` y `umount` de tmpfs, montajes bind, remontajes de solo lectura y más discos (`vda`, `vdb`, … como en Linux). Desde la etapa 33 un programa que pide más memoria de la que hay ya no se cae: como Linux, el núcleo termina el proceso que más memoria usa (`oom_score_adj` lo sube o lo baja en la lista) y lo registra, y se respetan los límites de `ulimit` de espacio de direcciones, archivos abiertos, tamaño de archivo, tiempo de CPU y procesos. Desde la etapa 34 también están las llamadas al sistema de Linux que esperan los bucles de eventos, los vigilantes de archivos y los programas de varios procesos: `timerfd`, `signalfd`, `inotify`, `memfd_create`, `waitid`, `preadv`/`pwritev`, `copy_file_range`, `close_range` y la memoria compartida, los semáforos y las colas de mensajes de System V (`ipcs` e `ipcrm` funcionan). Desde la etapa 35 también habla IPv6: eth0 recibe una dirección de enlace local y otra global a partir del anuncio del router (SLAAC), el descubrimiento de vecinos encuentra a las demás máquinas, `ping6` funciona y TCP y UDP van sobre sockets `AF_INET6`; un socket en `::` acepta también clientes IPv4 salvo con `IPV6_V6ONLY` (`ip -6 addr` y `/proc/net/tcp6` lo muestran). Desde la etapa 36 hay también `/sys` y `/dev/rtc0`: las CPU, las tarjetas de red, los discos y el reloj del hardware se leen en `/sys` como en Linux (`/sys/class/net/eth0/address`, `/sys/devices/system/cpu/online`), y `hwclock` lee y ajusta ese reloj. Desde la etapa 37 la pantalla muestra también coreano, japonés, chino y otras escrituras: la consola lee UTF-8, dibuja esos caracteres con GNU Unifont y da dos columnas a los anchos (hangul, CJK), contadas igual que `wcwidth` de musl, así que el cursor de bash no se desplaza (`cat /usr/share/ferrox/hello-unicode.txt`). Desde la etapa 38 una tarea puede quedar encerrada en un archivo de políticas que el núcleo hace cumplir y que nadie puede quitar, ni siquiera root: qué rutas puede leer y escribir, qué programas puede ejecutar y a qué equipos y puertos puede conectarse (nombres como `*.github.com` se aprenden de las respuestas DNS que recibe). `sandbox -f agent -- bash` abre así una sesión para un agente; dentro, `sudo` no da root y cada negativa queda en el registro de auditoría. Los servidores web se ejecutan ahora como `www-data`, cada uno dentro de su propia política. Desde la etapa 39 hay dos ediciones. La imagen core solo lleva BusyBox, las herramientas de Ferrox y el cargador de musl: su sistema de archivos raíz ocupa 2,53 MB, y núcleo y raíz comprimidos suman 2,12 MB, alrededor de una novena parte de la ISO Core de Tiny Core (19,5 MiB). La imagen completa conserva todo lo anterior (18,37 MB comprimida, todavía menos que los 24,7 MiB de CorePure64). En la imagen core, los programas grandes (Python con pip, git, curl, OpenSSL, bash, nano, Lua, pigz) se instalan como paquetes firmados con `pkg install python`. Desde la etapa 40 el heap del núcleo empieza con 4 MiB y crece solo cuando hace falta, y los archivos del initrd se leen donde los dejó el cargador en vez de copiarse, así que la imagen core arranca con 48 MB de RAM y la completa con 128 MB, usando unos 5,5 MB al lanzar el primer programa (antes 193,7 MiB). Desde la etapa 41 syslogd, klogd y crond arrancan al inicio (los registros van a /var/log/messages y `crontab -e` funciona), y la imagen completa lleva la base de datos de zonas horarias de IANA, así que `TZ=Asia/Seoul date` y `zoneinfo` de Python funcionan; `ferrox.tz=` en la línea de comandos del núcleo fija la zona. Desde la etapa 42 hay archivos de publicación para descargar: el núcleo descomprime él mismo un initrd comprimido con xz, dentro solo guarda una fuente con hangul y latín (la imagen completa carga la fuente entera desde su initrd), y el núcleo release ocupa 1,50 MB. La edición core para una microVM son dos archivos, núcleo e initrd, 2,57 MB en total, y una ISO core que arranca con BIOS o UEFI ocupa 3,61 MB (`python3 tools/mkdist.py`). El núcleo completo tiene unas 30.000 líneas: una sola persona puede leerlo entero.

```text
$ git clone https://github.com/bgm5768/ferrox && cd ferrox
$ cargo run          # compila el sistema y lo arranca en QEMU con 4 CPU
```

<p align="center">
  <img src="screenshots/21-stage20-sudo.png" alt="Ferrox: inicio de sesión como user y después sudo id, sudo tty y su - en bash" width="88%">
  <br>
  <sub>Arranca directamente en una shell de root: <code>ls -al</code>, <code>uname -a</code> e <code>history</code> funcionan como en Linux, con BusyBox sin modificar sobre el propio núcleo de Ferrox.</sub>
</p>

## Por qué Ferrox

| | |
|---|---|
| 🦀 **Núcleo con memoria segura** | Al estar escrito en Rust, el propio lenguaje descarta clases enteras de errores típicos de los núcleos en C (desbordamientos de búfer, uso tras liberar). `unsafe` solo aparece donde se toca el hardware. |
| 🛡️ **Endurecido de serie** | W^X obligatorio: ningún programa puede mapear memoria que sea a la vez escribible y ejecutable (Linux lo permite por defecto). Además, ASLR para pila, montículo y mmap, NX, SMEP y UMIP. |
| 🧱 **Una valla alrededor de cada tarea** | Desde la etapa 38 un archivo de políticas decide qué puede leer, escribir, ejecutar y a qué puede conectarse un árbol de procesos, y el núcleo lo hace cumplir: los enlaces simbólicos y duros, los trucos con `argv[0]`, setuid, el cargador dinámico y la memoria JIT no sirven para saltárselo, y no se puede quitar. Los servicios se ejecutan como `www-data` dentro de sus propias políticas. |
| 🐧 **Ejecuta programas de Linux tal cual** | Unas 180 llamadas al sistema de Linux x86_64. Los programas enlazados con musl, de forma estática o dinámica, funcionan sin cambios: BusyBox, con unas 400 órdenes, es el espacio de usuario por defecto, y además Lua 5.4 y pigz con 4 hilos, con una salida idéntica a la de Linux. Una tty real (termios, control de trabajos), propietarios y permisos de archivos, enlaces simbólicos, `/proc` y `/dev` hacen que `vi`, `top` o `ps` se sientan como en casa. |
| 🔏 **Paquetes firmados** | El gestor de paquetes `pkg` solo acepta repositorios firmados con claves Ed25519 en las que el sistema confía. Cada paquete se verifica con SHA-256, se rechazan los índices antiguos (protección contra la reversión) y las claves se pueden rotar. |
| 💾 **Tus archivos se quedan** | `/disk` es un sistema de archivos real en disco. Lo que escribes ahí sigue ahí después de reiniciar, sin listas de copias de seguridad que mantener. |
| 🔁 **Servicios que vuelven** | El gestor de servicios `svd` arranca tus servidores al iniciar, los reinicia si fallan (esperas de 1, 2, 4 … 30 s) y guarda sus registros en `/var/log`. Se controla con `svc`. |
| ⚡ **Pensado para muchos núcleos** | SMP con colas de ejecución por CPU y robo de trabajo, bloqueos por conexión TCP y virtio-net con una cola de recepción e interrupción MSI-X por CPU. Un verificador del orden de bloqueos integrado informa de 0 infracciones bajo carga. |
| ↩️ **Deshaz la última orden** | El núcleo anota lo que cada orden cambia en los archivos. `undo` devuelve una carpeta borrada o un archivo sobrescrito y `undo redo` lo repite (etapa 50), también después de reiniciar o de un corte de luz (etapa 55). |
| 🔑 **Tus claves se quedan fuera** | En la VM solo hay fichas sustitutas. La clave real la añade un proxy en tu equipo, y solo a las peticiones que permitiste (etapa 52). |
| ✅ **Probado en cada etapa** | 882 pruebas automáticas arrancan el sistema y comprueban desde las órdenes de la shell y las teclas hasta los paquetes, la red y los hilos, en BIOS, UEFI y PVH, con 4 CPU y con 1 CPU, y en una microvm de QEMU. |

## De un vistazo

| | |
|---|---|
| Núcleo | unas 30.000 líneas de Rust |
| Dos ediciones | core: raíz de 2,58 MB, 3,28 MB para descargar (núcleo + initrd xz), ISO de 4,33 MB; completa: 42,80 MB, initrd xz de 17,51 MB, ISO de 20,88 MB ([comparación con Tiny Core](docs/stages/stage-39.md), [etapa 53](docs/stages/stage-53.md)) |
| Memoria | funciona con 256 MB |
| Programas incluidos | bash, sudo, nano, man (mandoc), OpenSSL, git, Python 3.12 con pip, GNU coreutils, BusyBox (unas 400 órdenes), 25 herramientas nativas en Rust, 30 programas en C, Lua, pigz |
| Red | pila TCP/IP propia, controladores virtio-net (multicola) y e1000 |
| Servidor web | unas 9.200 peticiones/s con 4 CPU (QEMU sin KVM, red tap, 32 conexiones) |

## Inicio rápido

Solo necesitas **Rust** (con [rustup](https://rustup.rs)) y **QEMU**. La versión nightly exacta está fijada en `rust-toolchain.toml` y se instala sola en la primera compilación.

<details open>
<summary><b>Windows</b></summary>

1. Instala Rust con `rustup-init.exe` de [rustup.rs](https://rustup.rs) y [Git for Windows](https://git-scm.com/download/win).
2. Instala QEMU con el instalador para Windows enlazado en [qemu.org/download](https://www.qemu.org/download/#windows). El firmware UEFI viene incluido.
3. Añade `C:\Program Files\qemu` al `PATH`, o indica a Ferrox dónde está QEMU:
   ```bat
   set QEMU=C:\Program Files\qemu\qemu-system-x86_64.exe
   ```
4. En una terminal:
   ```bat
   git clone https://github.com/bgm5768/ferrox
   cd ferrox
   cargo run
   ```

Compilar directamente en Windows es una opción nueva y todavía no se ha probado en un PC con Windows real. Si algo falla, [abre una incidencia](https://github.com/bgm5768/ferrox/issues).
</details>

<details>
<summary><b>macOS</b></summary>

```sh
brew install qemu          # incluye el firmware UEFI
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
También funciona en Apple silicon: QEMU emula x86_64, un poco más despacio.
</details>

<details>
<summary><b>Linux</b></summary>

```sh
sudo apt install qemu-system-x86 ovmf        # Ubuntu, Debian
sudo dnf install qemu-system-x86 edk2-ovmf   # Fedora
sudo pacman -S qemu-full edk2-ovmf           # Arch
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
</details>

Otras formas de arrancar:

```sh
cargo run -- bios            # arranque BIOS clásico (sin firmware UEFI)
MYOS_SMP=1 cargo run         # una CPU en lugar de cuatro
cargo run -- images          # muestra las rutas de las imágenes (para grabarlas en un USB)
MYOS_PROFILE=core cargo run  # la pequeña edición core (Windows: set MYOS_PROFILE=core)
python3 tools/size_report.py # qué lleva cada edición y cuánto ocupa
```

En la edición core, los programas grandes llegan como paquetes firmados. Crea una clave de firma una vez, compila y sirve los paquetes:

```sh
python3 tools/pkgtool.py keygen me     # keys/me.pub entra en la imagen en la siguiente compilación
cargo build
python3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/
python3 tools/pkgtool.py serve repo-ports
MYOS_PROFILE=core cargo run           # en otra terminal; dentro: pkg update; pkg install python git
```

### Prueba esto

```text
ferrox login: root        contraseña ferrox (o user / user)
sudo id                   como user: una orden como root
nano notes.txt            Ctrl+O guarda, Ctrl+X sale
man bash                  páginas de manual, q para salir (y man ferrox)
ls -al /etc               las órdenes de Linux de siempre (BusyBox)
vi hello.txt              i para escribir, Esc, :wq para guardar
top                       lista de procesos, q para salir
history                   también flecha arriba, Tab, Ctrl+Z, jobs y fg
ping -c 3 10.0.2.2        el anfitrión, con el TCP/IP propio de Ferrox
svc                       servicios arrancados al iniciar (web, www, ssh, https)
lua /home/hello.lua       Lua 5.4 sin modificar
cthread                   25 pruebas de hilos de Linux
echo hi > /disk/note.txt  sigue ahí después de reiniciar
lockstat                  estadísticas de bloqueos y CPU de Ferrox
poweroff                  apaga
```

Mientras se ejecuta, abre <http://127.0.0.1:5581/> (servidor web con epoll) y <http://127.0.0.1:5582/> (BusyBox httpd) en tu ordenador, o entra desde una terminal con `ssh -p 5522 user@127.0.0.1` (contraseña `user`; también funciona el cliente OpenSSH que viene con Windows 10 y 11). <https://127.0.0.1:5543/> sirve las mismas páginas por HTTPS con un certificado autofirmado.

<details>
<summary><b>Prueba el gestor de paquetes firmados</b></summary>

Crea tu clave de firma una vez, vuelve a compilar para que la imagen confíe en ella y sirve el repositorio de ejemplo (en Windows usa `py` en lugar de `python3`):

```sh
python3 tools/pkgtool.py keygen mykey     # la clave secreta queda fuera de la carpeta del proyecto
cargo build                               # incluye keys/mykey.pub en la imagen
python3 tools/pkgtool.py all              # compila, indexa y firma los paquetes de ejemplo
python3 tools/pkgtool.py serve repo       # los sirve en 127.0.0.1:8080
```

En otra terminal ejecuta `cargo run` y, dentro de Ferrox:

```text
pkg update                signature ok: signed by mykey
pkg install motd          instala motd y sus dependencias
motd
```
</details>

## Galería

<table>
  <tr>
    <td><img src="screenshots/12-stage11-linux-c-programs.png" alt="Programas en C y Lua ejecutándose sin cambios"></td>
    <td><img src="screenshots/10-stage10-signatures.png" alt="Se rechazan repositorios sin firmar o falsificados"></td>
  </tr>
  <tr>
    <td align="center"><sub>Programas en C y Lua compilados para Linux, sin cambios</sub></td>
    <td align="center"><sub>Se rechazan los repositorios sin firmar o falsificados</sub></td>
  </tr>
  <tr>
    <td><img src="screenshots/19-stage18-virtio-net.png" alt="virtio-net reparte los paquetes recibidos entre 4 CPU"></td>
    <td><img src="screenshots/01-uefi-shell.png" alt="Registro de arranque UEFI, procesos, ping y el disco"></td>
  </tr>
  <tr>
    <td align="center"><sub>virtio-net reparte los paquetes recibidos entre 4 CPU</sub></td>
    <td align="center"><sub>Arranque UEFI, procesos, ping y el disco persistente</sub></td>
  </tr>
</table>

## Cómo encaja todo

```mermaid
flowchart TB
  subgraph user["Espacio de usuario (anillo 3)"]
    rust["Herramientas de Ferrox en Rust<br/>fsh · pkg · svd · svc"]
    linux["Programas de Linux estáticos<br/>bash · sudo · nano · man · BusyBox · Lua · pigz · tu código C"]
  end
  subgraph kernel["Núcleo de Ferrox (Rust)"]
    abi["Llamadas de Ferrox · llamadas al sistema de Linux x86_64"]
    core["Procesos e hilos · planificador por CPU · memoria virtual (W^X, ASLR)"]
    io["VFS · MyFS v2 en /disk · /proc · tty y pty · TCP/IP · AF_UNIX · señales · epoll"]
    drv["virtio-net · e1000 · ATA · teclado · framebuffer · APIC y MSI-X"]
  end
  rust --> abi
  linux --> abi
  abi --> core --> io --> drv
```

## Límites, con sinceridad

Ferrox es un proyecto personal para aprender; todavía no sustituye a Linux.

- **Solo se ha probado en QEMU.** El arranque desde USB en un PC real está documentado, pero no se ha comprobado en hardware real.
- **Solo consola de texto.** Todavía no hay gráficos ni ratón. El coreano y otras escrituras se ven en pantalla (etapa 37), pero aún no hay un método de entrada para escribirlos con el teclado.
- **El enlace dinámico es solo con musl.** Los programas compilados con glibc (la mayoría de distribuciones de Linux) aún no funcionan, ni hay IPv6.
- **En parte BusyBox.** bash, nano, man, sudo, git, Python y GNU coreutils (`ls`, `cp`, `sort` ...) son los de verdad, pero `grep`, `sed`, `awk`, `find`, `tar` y la shell `/bin/sh` siguen siendo los de BusyBox, así que ahí pueden faltar opciones poco comunes de GNU.
- **Un corte de luz puede perder el último segundo.** El diario (journal, etapa 55) mantiene íntegros los nombres y las carpetas de `/disk` y conserva el historial de deshacer, pero puede faltar el contenido escrito más o menos en el último segundo y sin sincronizar. Un archivo en `/disk` puede ocupar hasta 4 GiB.
- **Una sola pantalla, contraseñas públicas.** Se inicia sesión en la pantalla de QEMU o por SSH (todavía sin segunda terminal), las contraseñas por defecto son públicas (SSH solo se reenvía a 127.0.0.1), el certificado HTTPS es autofirmado y ssh y el servicio del reloj aún se ejecutan como root (los servicios web, como `www-data` desde la etapa 38).
- **Los fallos de página siguen tomando el gran bloqueo del núcleo,** así que los servidores que hacen muchos fork aún no escalan con más CPU.
- Las mediciones se hicieron en QEMU sin KVM. En hardware real los números serán distintos.

Lo siguiente en la [hoja de ruta](docs/ROADMAP.md): probar un `apk` de Alpine de verdad, arrancar los paquetes de Tiny Core tal cual, una comparación lado a lado con Tiny Core en KVM, y el rendimiento.

## Construido en 51 etapas

Cada etapa es un commit, así que puedes ver cómo crece un sistema operativo desde cero. Haz clic en un commit para ver todo el código en ese momento (o usa `git checkout <commit>`). Las notas detalladas de cada etapa están en coreano en [docs/stages](docs/stages/README.md).

| Etapa | Commit | Qué se añadió | Notas |
|---|---|---|---|
| 1 | [`070d605`](https://github.com/bgm5768/ferrox/tree/070d605558494e8026294f48614b875746fe04f0) | Arranque BIOS, salida de texto VGA, registro por puerto serie | en el commit |
| 2 | [`ad24319`](https://github.com/bgm5768/ferrox/tree/ad243192b1acb8302afa461e4d3301961add2bc2) | Excepciones de CPU, interrupciones de temporizador y teclado, paginación y montículo del núcleo | en el commit |
| 3 | [`46e374c`](https://github.com/bgm5768/ferrox/tree/46e374c7aba17f96ce01c13cff709d043c6a2a75) | Multitarea: pilas de tareas, cambios de contexto, planificador por temporizador | en el commit |
| 4 | [`ec841c9`](https://github.com/bgm5768/ferrox/tree/ec841c9be1a510ac6d7e22cf729fdaf36c3dd932) | Programas en modo usuario (anillo 3) y llamadas al sistema | [etapa 4](docs/stages/stage-04.md) |
| 5 | [`839c57c`](https://github.com/bgm5768/ferrox/tree/839c57ca58895814082c97db28c5680f254f67b3) | Controlador de disco ATA y un sistema de archivos que sobrevive a los reinicios | [etapa 5](docs/stages/stage-05.md) |
| 6 | [`e762793`](https://github.com/bgm5768/ferrox/tree/e762793de77b2fa6e7921220711d2f86f460ef72) | Tarjeta de red e1000 y una pila TCP/IP escrita desde cero | [etapa 6](docs/stages/stage-06.md) |
| 7 | [`16ab210`](https://github.com/bgm5768/ferrox/tree/16ab210750a3b74ccb72f7e4f8543f0b419cfb4b) | Arranque UEFI y consola sobre framebuffer de píxeles | [etapa 7](docs/stages/stage-07.md) |
| 8 | [`303f87f`](https://github.com/bgm5768/ferrox/tree/303f87f284436d87c69fa9c924e19728b129ffec) | fork (copia en escritura), exec, waitpid, tuberías y una nueva shell | [etapa 8](docs/stages/stage-08.md) |
| 9 | [`b37b418`](https://github.com/bgm5768/ferrox/tree/b37b418ea939a323bc69e08371bfddbf034b3753) | Gestor de paquetes: sbrk y montículo de usuario, formato `.mpk`, `pkg` | [etapa 9](docs/stages/stage-09.md) |
| 10 | [`cc09763`](https://github.com/bgm5768/ferrox/tree/cc09763394d30778dd6aa032f59514e403d22f7e) | Firma de paquetes Ed25519, rotación de claves, protección contra la reversión | [etapa 10](docs/stages/stage-10.md) |
| 11 | [`9005af3`](https://github.com/bgm5768/ferrox/tree/9005af3309fccfa972224e652f5e1253163188cd) | Llamadas al sistema de Linux x86_64: programas C estáticos con musl y Lua 5.4 | [etapa 11](docs/stages/stage-11.md) |
| 12 | [`e174eae`](https://github.com/bgm5768/ferrox/tree/e174eae3d2f12f6987f8f91498b54a621194f7f9) | Señales POSIX, sockets TCP/UDP de Linux, BusyBox wget/nc/httpd | [etapa 12](docs/stages/stage-12.md) |
| 13 | [`c1382a5`](https://github.com/bgm5768/ferrox/tree/c1382a57e47302894f0c5acf48279a25f080b9d1) | Hilos de Linux (clone, futex) y pigz 2.8 | [etapa 13](docs/stages/stage-13.md) |
| 14 | [`11608ce`](https://github.com/bgm5768/ferrox/tree/11608ce52ff121c38f792fd460e8de0c71e6ca95) | SMP, epoll, gestor de servicios `svd`, W^X, ASLR, SMEP, UMIP | [etapa 14](docs/stages/stage-14.md) |
| 15 | [`f45ea6b`](https://github.com/bgm5768/ferrox/tree/f45ea6b2d68c94a5e8460051ba19fb20a4fd06df) | División del gran bloqueo del núcleo, verificador del orden de bloqueos y `lockstat` | [etapa 15](docs/stages/stage-15.md) |
| 16 | [`2d021b3`](https://github.com/bgm5768/ferrox/tree/2d021b37544637f55aabef173c2f6f654246ccb7) | Colas de ejecución por CPU y robo de trabajo | [etapa 16](docs/stages/stage-16.md) |
| 17 | [`c2ecdf0`](https://github.com/bgm5768/ferrox/tree/c2ecdf0f7ceb4a655740663985f9fa870427162d) | Bloqueos por conexión TCP y despertares por socket | [etapa 17](docs/stages/stage-17.md) |
| 18 | [`c77b666`](https://github.com/bgm5768/ferrox/tree/c77b666b0cb5306f0280e5cfa645bcd036961ad4) | virtio-net multicola, con la recepción repartida entre CPU | [etapa 18](docs/stages/stage-18.md) |
| 19 | [`e1177a9`](https://github.com/bgm5768/ferrox/tree/e1177a91da892aaabf7a9913ff4a3ea95ab20040) | Órdenes básicas de Linux: BusyBox y ash, tty, permisos, enlaces, `/proc` | [etapa 19](docs/stages/stage-19.md) |
| 20 | [`8a60121`](https://github.com/bgm5768/ferrox/tree/8a60121784d324b3f3427e9dc6722949d39e76fa) | Inicio de sesión, root, setuid, `su`, `sudo`, bash de verdad, nano, `man`, pseudoterminales, sockets AF_UNIX | [etapa 20](docs/stages/stage-20.md) |
| 21 | [`a408edf`](https://github.com/bgm5768/ferrox/tree/a408edf2c2fc985c410b686e8852ad02d93f3063) | Servidor y cliente SSH (dropbear), scp y SFTP, servidor HTTPS con mbedTLS, curl con los certificados raíz de Mozilla | [etapa 21](docs/stages/stage-21.md) |
| 22 | [`93e5368`](https://github.com/bgm5768/ferrox/tree/93e53687557288d0bbe00f8512d0738841f7ae65) | Arranque sin firmware ni cargador de arranque (PVH, QEMU microvm), tiempo de arranque y memoria medidos por el núcleo | [etapa 22](docs/stages/stage-22.md) |
| 23 | [`e284cbd`](https://github.com/bgm5768/ferrox/tree/e284cbd8488f97930baa220a0d5b01e6ab3e52a8) | MicroVM al estilo de Firecracker: red virtio-mmio, CPU desde la tabla MP sin ACPI, arranque sin RTC, inicio de sesión por consola serie, `ip=` y `ferrox.time=` en la línea de órdenes | [etapa 23](docs/stages/stage-23.md) |
| 24 | [`e545181`](https://github.com/bgm5768/ferrox/tree/e5451818a6423678dfa91ac236328a3f838a3a60) | Discos virtio-blk por PCI y virtio-mmio, para que una microVM guarde archivos en `/disk`; una sola capa de disco para ATA y virtio-blk; `poweroff` termina la VM sin ACPI | [etapa 24](docs/stages/stage-24.md) |
| 25 | [`dc16751`](https://github.com/bgm5768/ferrox/tree/dc16751e47efbee3bb86886ffba03d6e081db527) | Arranca en máquinas sin PIT ni PIC (como Cloud Hypervisor): temporizador del APIC local, interrupciones por el I/O APIC, TSC medido sin PIT; `poweroff` por la FADT de ACPI | [etapa 25](docs/stages/stage-25.md) |
| 26 | [`f987b64`](https://github.com/bgm5768/ferrox/tree/f987b641cda7d357606e657b85c704a68a30907d) | Enlazado dinámico: el núcleo carga el cargador de musl `/lib/ld-musl-x86_64.so.1`, bibliotecas compartidas en `/lib`, `dlopen`, `ldd` y `AT_SECURE` para programas setuid | [etapa 26](docs/stages/stage-26.md) |
| 27 | [`f8ce86a`](https://github.com/bgm5768/ferrox/tree/f8ce86a1a40a43d4b6ae4bcf88b86eafa7d81f50) | git 2.43 y Python 3.12 (sqlite3, ctypes, asyncio, multiprocessing) sin modificar; memoria compartida de verdad: `mmap` con `MAP_SHARED`, futex entre procesos, `/dev/shm` | [etapa 27](docs/stages/stage-27.md) |
| 28 | [`163d197`](https://github.com/bgm5768/ferrox/tree/163d1978f10295b5a46ceb67fc293d33eee12e0d) | GNU coreutils 9.7 (`ls`, `cp`, `sort`, `date`, `df` y unas noventa más) en un solo programa con un enlace por nombre; `eventfd` en el núcleo; `/proc/self/mountinfo` | [etapa 28](docs/stages/stage-28.md) |
| 29 | [`256b398`](https://github.com/bgm5768/ferrox/tree/256b398488e1af67c91516765bd1d1241c11dc35) | Reloj sincronizado con el anfitrión: `sntp` y `ntpd` al arrancar con `ferrox.ntp=`, `adjtimex` y `clock_adjtime`, un reloj de nanosegundos y el reloj de pared de kvmclock en KVM | [etapa 29](docs/stages/stage-29.md) |
| 30 | [`cf9f88e`](https://github.com/bgm5768/ferrox/tree/cf9f88e0d489f35e4cd6dc7eff44cbe982c7af56) | Registro de auditoría del núcleo: cada programa iniciado, archivo cambiado y conexión de red como una línea JSON, en `/proc/audit` y fuera de la VM por un segundo puerto serie, sin forma de apagarlo | [etapa 30](docs/stages/stage-30.md) |
| 31 | [`79795b3`](https://github.com/bgm5768/ferrox/tree/79795b3a83e1c22f5d3886651544615aee4c2dd0) | TLS para Python, git y pip: OpenSSL 3.5 dentro de Python (`ssl`, https en `urllib`), git clona por https, pip 24.0 y la orden `openssl` | [etapa 31](docs/stages/stage-31.md) |
| 32 | [`c1f005a`](https://github.com/bgm5768/ferrox/tree/c1f005a0bfce84ae7da7ea6c153b6c658f00b470) | El sistema de archivos raíz en un disco (`root=/dev/vda`, sin initrd, los cambios sobreviven al reinicio), `mount`/`umount` (tmpfs, bind, remontaje de solo lectura, varios discos `vda`, `vdb`, …), una caché de bloques mayor con lectura anticipada | [etapa 32](docs/stages/stage-32.md) |
| 33 | [`d1e89ef`](https://github.com/bgm5768/ferrox/tree/d1e89ef94dbbd2872c935e0c040cd4474efa6f7a) | Falta de memoria y límites de recursos: un OOM killer que termina el proceso que más memoria usa (`oom_score_adj`, registrado en `dmesg` y en la auditoría), límites de `setrlimit`/`prlimit64` de espacio de direcciones, archivos abiertos, tamaño de archivo, tiempo de CPU y procesos, `/proc/<pid>/limits` | [etapa 33](docs/stages/stage-33.md) |
| 34 | [`3e58f09`](https://github.com/bgm5768/ferrox/tree/3e58f09147cfac4c021902d58e770bdaffa8324b) | Llamadas al sistema de Linux para bucles de eventos y programas de varios procesos: `timerfd`, `signalfd`, `inotify`, `memfd_create`, `waitid`, `preadv`/`pwritev`, `copy_file_range`, `close_range` y memoria compartida, semáforos y colas de mensajes de System V (`ipcs`, `/proc/sysvipc`) | [etapa 34](docs/stages/stage-34.md) |
| 35 | [`0fc908c`](https://github.com/bgm5768/ferrox/tree/0fc908cc3155ad3992847b8e6b586f7b0e7e364b) | IPv6: direcciones de enlace local y SLAAC, descubrimiento de vecinos, `ping6`, sockets TCP y UDP `AF_INET6` con doble pila e `IPV6_V6ONLY`, `/proc/net/if_inet6` e `ip -6` | [etapa 35](docs/stages/stage-35.md) |
| 36 | [`b963c93`](https://github.com/bgm5768/ferrox/tree/b963c93856ae92bfd8165abd4bca0a62aa06f4b9) | `/sys` (CPU, tarjetas de red y estadísticas, discos, reloj del hardware), `/dev/rtc0` y `hwclock` | [etapa 36](docs/stages/stage-36.md) |
| 37 | [`83741c3`](https://github.com/bgm5768/ferrox/tree/83741c320a47a412172ccaecf31dd31f5a675afb) | Coreano en pantalla: consola UTF-8, GNU Unifont (unos 60.000 glifos), caracteres anchos en dos columnas contadas como `wcwidth` de musl, `/proc/console`, `iutf8` | [etapa 37](docs/stages/stage-37.md) |
| 38 | [`4dd65a9`](https://github.com/bgm5768/ferrox/tree/4dd65a916140f488dc901e20b36a45589a8c79ae) | Permisos por proceso: un archivo de política por sesión decide rutas de lectura y escritura, programas ejecutables, hosts y puertos alcanzables; lo aplica el kernel y ni root puede quitarlo; `sandbox`, los servidores web corren como `www-data` | [etapa 38](docs/stages/stage-38.md) |
| 39 | [`69d7496`](https://github.com/bgm5768/ferrox/tree/69d749688b0fb99a848c42859df137b00fce841c) | Dos ediciones: una imagen core (BusyBox y las herramientas de Ferrox, raíz de 2,53 MB) y la completa; los programas grandes como paquetes `pkg` firmados para la core; los programas de prueba solo en la imagen de pruebas; `tools/size_report.py` | [etapa 39](docs/stages/stage-39.md) |
| 40 | [`cba54eb`](https://github.com/bgm5768/ferrox/tree/cba54eb593b0d0e395efc271d9e45b9eea365bac) | Memoria: el heap del núcleo crece cuando hace falta, los bloques grandes devuelven su memoria, los archivos del initrd se leen en su sitio, `/tmp` hasta la mitad de la RAM; arranca con 48 MB (core) y 128 MB (completa) | [etapa 40](docs/stages/stage-40.md) |
| 41 | [`7b7c324`](https://github.com/bgm5768/ferrox/tree/7b7c3241c2fb3bbddd2955c37ed9f2adced2f7ed) | Lo básico de Linux: syslogd, klogd y crond al arrancar (`/var/log/messages`, crontab), la base de zonas horarias de IANA (`/usr/share/zoneinfo`), `ferrox.tz=` en la línea de comandos del núcleo | [etapa 41](docs/stages/stage-41.md) |
| 42 | [`eced62f`](https://github.com/bgm5768/ferrox/tree/eced62fbed980110bbc297a1f66f705892fe5003) | Archivos de publicación: un initrd xz que el núcleo descomprime, un núcleo release de 1,50 MB (dentro solo glifos hangul y latinos; la fuente entera va en el initrd de la imagen completa), un par núcleo + initrd para microVM (core 2,57 MB) y una ISO que arranca con BIOS y UEFI (core 3,61 MB), `tools/mkdist.py` | [etapa 42](docs/stages/stage-42.md) |
| 43 | [`d6440d7`](https://github.com/bgm5768/ferrox/tree/d6440d7769a9366a9b17e29abc2e92158d16a97d) | `chroot`, bloqueos de archivo completo (`flock`) y las llamadas al sistema que usa `apk` de Alpine; el núcleo recuerda las rutas reales. Aún no se ha probado con un `apk` de verdad | [etapa 43](docs/stages/stage-43.md) |
| 44 | [`970010b`](https://github.com/bgm5768/ferrox/tree/970010b5a2ea53d317f17620cb8ac727689f4fc3) | Arranque más rápido: autopruebas solo si se piden, calibración del temporizador más corta, DHCP en segundo plano, un descompresor xz más rápido; el reloj ya no se atrasa al escribir en el disco | [etapa 44](docs/stages/stage-44.md) |
| 45 | [`ea0c7ea`](https://github.com/bgm5768/ferrox/tree/ea0c7ea65680e6010bcb32ca22568202a06d5fed) | Menos duplicados: un solo OpenSSL, libcurl y zlib; los procesos comparten las páginas de una misma biblioteca; imagen completa de 50,6 MB a 42,7 MB; si se agota la memoria solo termina el programa que la gastó | [etapa 45](docs/stages/stage-45.md) |
| 46 | [`4d8fddd`](https://github.com/bgm5768/ferrox/tree/4d8fdddd05c61eec617fb65aa951ea1cab9fc9d7) | Medir la compatibilidad con Linux: 48 de 50 programas de Ubuntu 24.04 sin modificar dan el mismo resultado que en Linux, tabla de todas las llamadas al sistema ([SYSCALLS.md](docs/SYSCALLS.md)); arreglos en hilos de programas glibc, gdb, límites y permisos, carpetas grandes, 1.024 procesos | [etapa 46](docs/stages/stage-46.md) |
| 48 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Más de Linux: `seccomp`, espacios de nombres de montaje e IPC, `ptrace` (strace, gdb), temporizadores y colas de mensajes POSIX, `pidfd`, atributos extendidos | [etapa 48](docs/stages/stage-48.md) |
| 50 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Deshacer la última orden: el núcleo anota lo que cada orden cambió en los archivos, `undo` lo devuelve y `undo redo` lo repite | [etapa 50](docs/stages/stage-50.md) |
| 51 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Ejecutar solo programas firmados: `off`, `log` o `enforce`, para toda la VM o para un solo trabajo (`sandbox -S`); el código máquina sin firmar no se ejecuta por ninguna vía | [etapa 51](docs/stages/stage-51.md) |
| 52 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Los secretos se quedan en el anfitrión: un proxy en tu equipo pone la clave real en las peticiones permitidas y la VM solo ve fichas sustitutas | [etapa 52](docs/stages/stage-52.md) |
| 53 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Controlar la VM desde el anfitrión por vsock: un SDK de Python y la orden `ferrox` ejecutan programas, copian archivos y deshacen, sin red | [etapa 53](docs/stages/stage-53.md) |
| 54 | [`8069cab`](https://github.com/bgm5768/ferrox/tree/8069cabde5d1ef1dcf4b1b4f9c2ed06f149de859) | Escrituras en disco más rápidas: `/disk` reúne el contenido en memoria y lo escribe en peticiones grandes alrededor de un segundo después, los discos IDE usan DMA y los demás programas siguen funcionando durante una escritura grande (4 MiB pasaron de 1,3 a unos 22 MB/s); `fsync` y `O_SYNC` se respetan por archivo | [etapa 54](docs/stages/stage-54.md) |
| 55 | [`314bc92`](https://github.com/bgm5768/ferrox/tree/314bc9204476e076c52c29cf418b79ff0233d550) | Archivos que sobreviven a un corte de luz: con el diario (journal), cada cambio de nombres y carpetas en `/disk` ocurre por completo o no ocurre. El historial de deshacer se guarda en el disco, así que `undo` funciona después de reiniciar o de un corte, y `undo list` marca la orden que quedó cortada | [etapa 55](docs/stages/stage-55.md) |

Para leer más (en coreano): [diseño de bloqueos](docs/LOCKING.md) · [hoja de ruta](docs/ROADMAP.md)

## Comentarios

Los informes de errores, preguntas e ideas son bienvenidos en [Issues](https://github.com/bgm5768/ferrox/issues). Si Ferrox te parece interesante, una ⭐ ayuda a que otros lo encuentren.

## Licencia

El código propio de Ferrox está bajo la [licencia MIT](LICENSE). El código de terceros que aparece abajo no está cubierto por ella y conserva su propia licencia.

### Código de terceros incluido

Fuentes originales sin modificar, o archivos compilados a partir de ellas:

- **BusyBox 1.36.1** (`c/busybox/busybox`): GNU GPL versión 2. De dónde viene el código fuente, el archivo de configuración y cómo se compila están en `c/busybox/`.
- **Lua 5.4.6** (`c/lua/`, `c/prebuilt/lua`): licencia MIT, Copyright © 1994–2023 Lua.org, PUC-Rio. El texto completo está al final de `c/lua/src/lua.h`.
- **GNU bash 5.3 y GNU nano 9.3** (`c/ports/bin/`): GNU GPL versión 3 o posterior. nano incluye ncurses 6.5 (MIT/X11). De dónde vienen las fuentes y cómo se compilan está en `c/ports/`.
- **mandoc 1.14.6 y sudo 1.9.17p2** (`c/ports/bin/`): licencia ISC (partes BSD y zlib). mandoc incluye zlib 1.3.1. Consulta `c/ports/README.md`.
- **dropbear 2026.95, el sftp-server de OpenSSH 10.2p1, mbedTLS 3.6.7 y curl 8.23.0** (`c/ports/bin/`): estilo MIT (dropbear, curl), BSD (sftp-server) y Apache-2.0 (mbedTLS). El paquete de certificados raíz se genera a partir de la lista de Mozilla (MPL 2.0). Consulta `c/ports/README.md`.
- **pigz 2.8 y zlib 1.3.1** (`c/pigz/pigz`): licencia zlib. Consulta `c/pigz/README.md`.
- **Fuente tipográfica** (`kernel/src/font.rs`): consulta `kernel/src/FONT-LICENSE.txt`.
- **Unifont** (`c/fonts/unifont.bin`, etapa 37; el subconjunto hangul y latino dentro del núcleo es `kernel/src/unifont-ko.bin`, etapa 42): glifos de GNU Unifont 15.1.01 bajo la SIL Open Font License 1.1; consulta `c/fonts/UNIFONT-LICENSE.txt` (igual que `kernel/src/UNIFONT-LICENSE.txt`). La tabla de anchos de caracteres viene de musl (MIT); consulta `kernel/src/WCWIDTH-LICENSE.txt`.
