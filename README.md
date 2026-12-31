# Puerto

[![Última versión de Puerto en GitHub](https://img.shields.io/github/v/release/spcanales/Puerto?label=%C3%BAltima%20versi%C3%B3n&color=128073&logo=github)](https://github.com/spcanales/Puerto/releases/latest)

by sp001

Puerto es una terminal para Windows (x64 y ARM64), Debian (amd64 y arm64) y macOS (Intel y Apple Silicon). Permite abrir sesiones locales y SSH en pestañas, dividir paneles, transferir archivos por SFTP y guardar contraseñas en el llavero del sistema. Usa Rust, Tauri 2, React, xterm.js, SQLite y un cliente SSH (russh en Windows y OpenSSH en macOS y Debian).

El proyecto toma como base [Electerm](https://github.com/electerm/electerm) y reutiliza sus temas y su importador de marcadores bajo la [licencia MIT de Electerm](licenses/Electerm.txt).

![Puerto con perfiles agrupados, pestañas y dos paneles SSH que muestran el estado de los servicios y las pruebas del proyecto](puerto-terminal.jpg)

*Con ⌘D puedes consultar los servicios y ejecutar pruebas en paralelo. Las capturas usan perfiles y datos de ejemplo.*

[Descargar la última versión para macOS, Windows y Debian](https://github.com/spcanales/Puerto/releases/latest) · [Publicar o recuperar una versión](#publicar-una-versión)

Los enlaces directos de las instrucciones siguientes corresponden a v0.14.0.

## Instalación en Windows

En **Configuración → Sistema → Acerca de**, busca **Tipo de sistema** y descarga el instalador correspondiente.

| Procesador | Instalador |
| --- | --- |
| Intel o AMD de 64 bits (x64) | [Puerto para Windows x64](https://github.com/spcanales/Puerto/releases/download/v0.14.0/Puerto-0.14.0-windows-x64-setup.exe) |
| ARM de 64 bits (ARM64) | [Puerto para Windows ARM64](https://github.com/spcanales/Puerto/releases/download/v0.14.0/Puerto-0.14.0-windows-arm64-setup.exe) |

Ejecuta el archivo `.exe`, elige el idioma y abre **Puerto** desde Inicio. El instalador es para el usuario actual. Necesita conexión a Internet si falta WebView2. Los instaladores carecen de firma digital. Puedes comprobar su integridad con `Get-FileHash` y comparar el resultado con [SHA256SUMS](https://github.com/spcanales/Puerto/releases/download/v0.14.0/SHA256SUMS).

- **Ctrl+Shift+T** abre PowerShell. **Ctrl+Shift+N** crea una conexión SSH.
- Escribe el nombre DNS o la IP del servidor. El cliente de Windows no lee los alias de `~/.ssh/config`. Si dejas el puerto y el usuario vacíos, usa el puerto 22 y tu usuario de Windows.
- Comprueba la huella del servidor antes de aceptar la primera conexión. Puerto guarda la huella y bloquea la conexión si cambia.
- Puedes elegir una clave privada, usar el agente SSH de Windows o introducir una contraseña. Si activas la opción de recordarla, Puerto la guarda en el Administrador de credenciales de Windows.
- Para editar archivos SFTP, usa **Editar con Bloc de notas**. Para documentos compatibles también puedes elegir **Abrir con…** o la aplicación predeterminada. Guarda en la misma ruta y espera la confirmación de la subida.

## Instalación en Debian

Usa un escritorio gráfico de Debian 12 o posterior. Ejecuta `dpkg --print-architecture` y descarga el paquete correspondiente.

| Procesador | Paquete |
| --- | --- |
| Intel o AMD de 64 bits (x86-64) | [puerto_0.14.0_amd64.deb](https://github.com/spcanales/Puerto/releases/download/v0.14.0/puerto_0.14.0_amd64.deb) |
| ARM de 64 bits (AArch64) | [puerto_0.14.0_arm64.deb](https://github.com/spcanales/Puerto/releases/download/v0.14.0/puerto_0.14.0_arm64.deb) |

En la carpeta de descarga, instala el paquete con sus dependencias.

```sh
sudo apt install "./puerto_0.14.0_$(dpkg --print-architecture).deb"
```

Abre **Puerto** en el menú de aplicaciones o ejecuta `puerto` como usuario normal. Para guardar contraseñas necesitas un servicio de secretos de escritorio compatible con Secret Service, como GNOME Keyring. Si no tienes uno, desmarca la casilla de almacenamiento y usa **Guardar y conectar**.

## Instalación en macOS

Abre el menú Apple y elige **Acerca de este Mac**. Comprueba el chip o procesador y descarga el ZIP correspondiente. Puerto requiere macOS 12 o posterior.

| Procesador | Descarga |
| --- | --- |
| Apple Silicon (serie M) | [Puerto para Mac ARM64](https://github.com/spcanales/Puerto/releases/download/v0.14.0/Puerto-0.14.0-macOS-arm64.zip) |
| Intel de 64 bits | [Puerto para Mac Intel](https://github.com/spcanales/Puerto/releases/download/v0.14.0/Puerto-0.14.0-macOS-x86_64.zip) |

Descomprime el ZIP y mueve **Puerto.app** a **Aplicaciones**. Las dos versiones tienen firma local ad hoc, sin notarización de Apple.

## Actualizaciones

Si usas Puerto 0.12.0 o una versión anterior, instala la última versión manualmente para activar el actualizador.

En **Preferencias → Actualizaciones** puedes desactivar la búsqueda automática al iniciar Puerto o pulsar **Buscar ahora**. La consulta se hace en segundo plano a [GitHub Releases](https://github.com/spcanales/Puerto/releases/latest). Si hay una versión estable más reciente, aparece un aviso en la barra inferior. Si el paquete todavía se está compilando, vuelve a buscar más tarde.

1. Pulsa el aviso y elige **Descargar**. Puerto selecciona el paquete para tu sistema y arquitectura. Puedes cerrar Preferencias durante la descarga.
2. Guarda tu trabajo y finaliza las transferencias y ediciones SFTP. Al confirmar la instalación se cerrarán las terminales y conexiones SSH.
3. En macOS y Debian pulsa **Instalar y reiniciar**. Debian solicitará autorización mediante el sistema. En Windows pulsa **Abrir instalador** y sigue los pasos del asistente. También puedes usar **Mostrar archivo** para instalar el paquete manualmente.

Puerto comprueba el tamaño y el SHA-256 publicado por GitHub al descargar y antes de instalar. En macOS también verifica la identidad, la versión, la arquitectura y la firma local del paquete. La comprobación de integridad depende de GitHub y de los permisos de publicación del repositorio.

## Uso

En Linux, la terminal abre `$SHELL` o, en su ausencia, Bash. En Windows y Linux, los atajos de la aplicación usan **Ctrl+Shift** en lugar de **⌘**. Copia y pega texto con **Ctrl+Shift+C** y **Ctrl+Shift+V**. **Ctrl+C** interrumpe el comando actual. Ajusta la fuente con **Ctrl++**, **Ctrl+−** y **Ctrl+0**. En la lista de archivos usa **Ctrl+C**, **Ctrl+X**, **Ctrl+V** y **Ctrl+A**.

Los siguientes atajos corresponden a macOS.

- **⌘T** abre zsh con tu configuración de inicio. Usa Tab para completar y las flechas para recorrer el historial de la shell.
- **⌘N** crea un perfil SSH. Admite un host o un alias de `~/.ssh/config`. El puerto y el usuario vacíos usan los valores de OpenSSH. Una clave es opcional. La primera conexión muestra la huella del servidor en la terminal. Compruébala antes de aceptarla.
- **⌘D** divide la pestaña en dos sesiones independientes. **⌘W** cierra el panel activo. Al cerrar el último se inicia otra terminal local.
- **⌘F** busca texto. **⌘B** oculta la barra lateral. **⌘,** abre preferencias. **⌘+** y **⌘−** ajustan la fuente.
- **SFTP** aparece en una sesión SSH. Tras autenticarte, ábrelo para navegar, descargar archivos y carpetas o subirlos desde el gestor de archivos. Puerto pregunta cómo resolver los nombres repetidos al subir y descargar.
- **Túnel local SSH** redirige un puerto de 127.0.0.1 a un destino accesible desde el servidor mientras esté abierta la sesión.

## Archivos SFTP

![Explorador SFTP junto a la terminal de Puerto, con una subida al 41 % y una descarga al 75 %](puerto-archivos.jpg)

- Selecciona archivos y carpetas, elige **Copiar** (⌘C) o **Cortar** (⌘X), abre otra carpeta del mismo explorador y pulsa **Pegar aquí** (⌘V). Cortar deja los originales en su sitio hasta que pegues. El portapapeles pertenece a esa sesión SFTP.
- Para mover la selección, arrástrala sobre una carpeta o sobre **↑** para subirla un nivel. **Esc** cancela el arrastre. El servidor mueve cada elemento mediante un cambio de ruta y puede rechazar movimientos entre volúmenes.
- Las copias incluyen archivos ocultos y carpetas vacías y omiten enlaces simbólicos. Puerto usa la extensión SFTP `copy-data` si está disponible. En su ausencia, transfiere los datos por bloques a través del equipo sin guardar una copia local en disco.
- Si una carpeta tiene el mismo nombre, elige **Omitir** o **Renombrar**. Al cancelar se conservan los movimientos completados y las partes de la carpeta ya copiadas.
- Arrastra carpetas y archivos juntos desde el gestor de archivos al explorador de Puerto. También puedes usar **Subir carpeta** o **Subir archivos**. Revisa la ruta y el recuento antes de confirmar la subida. Se incluyen los archivos ocultos y las carpetas vacías. Se omiten los enlaces simbólicos y los archivos especiales. Las carpetas existentes se combinan sin borrar los demás archivos.
- Si el archivo ya existe, revisa la ruta y ambos tamaños. **Sobrescribir** sustituye el archivo de destino. **Omitir** conserva el existente y continúa con el siguiente. **Renombrar** guarda ambas versiones. Puedes editar el nombre propuesto, por ejemplo `Informe (1).pdf`.
- **Aplicar a todos** repite la decisión para los siguientes conflictos del mismo lote, incluidas las subcarpetas. Al renombrar, Puerto numera cada copia con un nombre libre. No se aplica a otras transferencias. Si el destino es un enlace, una carpeta o el servidor no admite reemplazo seguro, solo puedes omitir o renombrar.
- Pulsa **Esc** o cierra la pregunta para seguir navegando. La transferencia espera hasta que pulses **Resolver** en su tarjeta. Puedes cancelarla mientras espera. Puerto excluye la espera del cálculo de velocidad y descuenta los bytes omitidos del total.
- Durante la preparación, Puerto calcula el tamaño total. La barra muestra el nombre actual, el porcentaje por bytes, los bytes transferidos y los elementos completados. El recuento incluye las carpetas. En una selección sin datos, el porcentaje se calcula por elementos. La barra llega al 100 % al confirmar el último elemento.
- Puedes navegar por otras carpetas e iniciar más subidas y descargas mientras se copian los archivos. Cada operación conserva la ruta elegida al iniciarla. Una selección múltiple cuenta como un lote. **Transferencias** muestra el archivo actual, la ruta remota, los bytes y el porcentaje de cada operación. Pulsa el encabezado para contraer o desplegar la lista.
- Cada subida y descarga muestra su **velocidad** y el **tiempo restante estimado** para completar el lote. Puerto calcula la velocidad con los bytes transferidos durante los últimos cinco segundos. Al reanudar, vuelve a medir sin contar el tiempo en pausa. Si no hay avance, deja de mostrar la estimación.
- Cada explorador admite cuatro transferencias simultáneas. Las adicionales quedan **En cola** y comienzan al liberarse un canal. Una transferencia en curso conserva su canal durante la pausa. Puedes cancelar o pausar también las que siguen en cola. Para evitar conflictos, espera a que termine la copia antes de reemplazar, mover o eliminar el mismo destino.
- **Pausar** detiene la subida o descarga al terminar el bloque en curso. **Reanudar** continúa desde ese punto mientras la sesión siga abierta. **Cancelar** descarta la copia parcial y detiene el resto del lote sin cerrar el explorador ni la terminal. Los elementos ya publicados se conservan. Una carpeta nueva descargada a medias se descarta completa. Al combinar con una carpeta existente, se conservan los archivos ya transferidos.
- Usa **Nueva carpeta** (carpeta con +) junto a **Actualizar**. Para cambiar el nombre de un archivo o una carpeta, usa **… → Renombrar…** o selecciona el elemento y pulsa **F2**. Puerto rechaza nombres que ya existan en esa ubicación.
- Un clic en el nombre de una carpeta abre su contenido. Marca archivos y carpetas con sus casillas, ⌘ y clic o ⇧ y clic para seleccionar un rango. **Todos** incluye los elementos visibles salvo enlaces simbólicos.
- **Descargar** pide la carpeta de destino, incluso para un solo archivo. Puerto conserva la estructura, los archivos ocultos y las carpetas vacías. Omite los enlaces simbólicos y muestra un aviso. Las carpetas nuevas aparecen con su nombre definitivo al completar la descarga.
- Usa **…** o clic derecho para abrir el menú de una selección. **Eliminar del servidor…** es permanente. Antes de eliminar carpetas, Puerto cuenta los archivos, las subcarpetas y los enlaces. La confirmación incluye el contenido oculto. Se eliminan los enlaces, sin seguirlos. Puerto vuelve a comprobar el contenido antes de empezar el borrado de cada carpeta. Una desconexión o un error de permisos durante el borrado puede dejar una carpeta parcialmente eliminada.
- Finaliza las ediciones activas en la sesión antes de renombrar o eliminar un archivo o una carpeta que lo contenga.
- Abre una copia con **TextEdit**, **Vista Previa** o **Abrir con…**. También puedes hacer doble clic para elegir una aplicación. Guarda en la misma ruta local y espera a ver **Guardado en el servidor** antes de cerrar la conexión. Guardar con otro nombre no actualiza el original.
- La sincronización y las transferencias siguen activas al cambiar de pestaña. Al pulsar **Finalizar edición** se detiene la sincronización de ese archivo. **Mostrar copia local en Finder** revela el archivo en la caché privada de Puerto. En macOS, las copias permanecen en `~/Library/Caches/cl.puerto.terminal/Ediciones/` hasta que se borren o se limpie la caché. En Linux, usa **Editar como texto**, **Aplicación predeterminada** o **Abrir con…**. **Mostrar carpeta local** abre la carpeta de la copia en `$XDG_CACHE_HOME/cl.puerto.terminal/Ediciones/` (por defecto, bajo `~/.cache`).
- Si el contenido remoto cambió, la subida se pausa y se conserva la copia local. Revisa ambas versiones antes de sustituir el archivo. El reemplazo utiliza un archivo temporal en la misma carpeta y requiere permisos de escritura y la extensión SFTP `posix-rename@openssh.com`. Se conservan los permisos básicos del archivo. El propietario, los enlaces duros y las ACL pueden cambiar al reemplazarlo.

## Cierre de conexiones

- Cerrar el explorador SFTP detiene sus operaciones y la sincronización de las copias abiertas. Puerto pide confirmación si hay actividad. La terminal SSH y su túnel continúan abiertos en su pestaña.
- Al cerrar un panel de terminal o una pestaña, Puerto cierra los canales SFTP asociados, la sesión de terminal y su túnel. Al cerrar la ventana o salir de la aplicación se cierran todas las sesiones. Puerto espera la salida de los procesos que inició y limpia los sockets temporales.
- Una transferencia interrumpida puede dejar elementos que ya se completaron. Si se pierde la conexión también puede quedar un archivo temporal. Los procesos que se independizaron de la terminal o se ejecutan en el servidor fuera de la sesión pueden continuar.

## Contraseña SSH

En **Nueva conexión** o **Editar conexión**, escribe la contraseña SSH y elige **Solo guardar** o **Guardar y conectar**. La casilla para guardar la contraseña en el llavero del sistema está activada inicialmente. Desmárcala si quieres usar la contraseña una sola vez al conectar.

- Con el campo vacío y sin contraseña guardada, el cliente SSH pide las credenciales que necesite en la terminal.
- Al editar, deja el campo vacío y la casilla marcada para conservar la contraseña. Escribe otra para reemplazarla. Desmarca la casilla y guarda para quitarla.
- Cambiar de host, usuario o puerto descarta la contraseña anterior al guardar. Eliminar el perfil también elimina su contraseña del Llavero.
- La contraseña se presenta una vez por sesión. Si falla, vuelve a escribirla en la terminal. La huella del servidor, las frases de paso de las claves y el segundo factor se comprueban por separado.
- La base SQLite guarda el indicador de contraseña guardada. El secreto queda en el Llavero. macOS puede solicitar acceso tras una actualización de la aplicación.

## Perfiles y privacidad

Importar perfiles acepta un JSON de marcadores de Electerm sin cifrar. Se conservan el nombre, host, usuario, puerto y carpeta de conexiones SSH compatibles. No se importan contraseñas, claves ni comandos de inicio. Revisa el host antes de conectar.

En Windows, los perfiles están en `%APPDATA%\cl.puerto.terminal\puerto.sqlite3` y las huellas de los servidores en la subcarpeta `hosts`. En Linux, los perfiles están en `$XDG_DATA_HOME/cl.puerto.terminal/puerto.sqlite3` (por defecto, bajo `~/.local/share`). En macOS se guardan en `~/Library/Application Support/cl.puerto.terminal/puerto.sqlite3`. La base local contiene metadatos y rutas de claves en claro. OpenSSH usa el agente y las frases de paso disponibles en el llavero de macOS. El historial lo gestiona cada shell. Cerrar una pestaña termina sus sesiones sin pedir confirmación.

## Publicar una versión

En [GitHub Releases](https://github.com/spcanales/Puerto/releases/new), elige el commit de `main`, crea una etiqueta como `v0.15.0` y publica el release. [Publicar Puerto](https://github.com/spcanales/Puerto/actions/workflows/release.yml) se inicia con [`release.published`](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#release), también para una versión preliminar. Crear solo el tag o guardar un borrador deja el flujo en espera.

La etiqueta fija el commit y la versión para todos los paquetes. El flujo ajusta los manifiestos de Rust, Tauri y npm en una copia de compilación. Mantiene intactos la etiqueta y el árbol de trabajo de `main`. El ZIP de fuentes incluye esos manifiestos ajustados.

| Sistema | Destinos de Actions | Archivo |
| --- | --- | --- |
| macOS | `macos-arm64`, `macos-x86_64` | ZIP con Puerto.app y firma ad hoc |
| Windows | `windows-x64`, `windows-arm64` | Instalador NSIS .exe |
| Debian 12 | `debian-amd64`, `debian-arm64` | Paquete .deb |
| Fuentes | `source` | ZIP del proyecto |

El paquete de Apple Silicon se publica de forma independiente de los otros cinco binarios y del ZIP de fuentes. Las subidas al mismo release se hacen por turnos. Cada una comprueba los SHA-256 con GitHub y actualiza `SHA256SUMS` con los paquetes ya disponibles. Solo los trabajos de publicación pueden escribir en el release.

**Iniciar Apple Silicon** solicita un Mac nativo (`macos-26`), deja un enlace en el resumen y termina. Sigue el resultado y los reintentos en [Puerto · Apple Silicon](https://github.com/spcanales/Puerto/actions/workflows/arm64.yml). Cada compilación ARM64 publica su ZIP en cuanto termina correctamente, aunque el flujo principal ya haya finalizado.

El entorno `puerto-arm64-5min` usa el [temporizador de GitHub](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments#wait-timer) de **5 minutos**. Durante la espera GitHub mantiene el trabajo en `waiting` sin reservar un equipo Ubuntu ni consumir minutos. Al vencer el plazo, un trabajo breve comprueba la cola una sola vez. Si el Mac sigue sin asignar o la asignación falló, pide un Mac Intel (`macos-15-intel`) para compilar ARM64. Una compilación nativa en curso o completada no activa el respaldo.

Después de verificar el ZIP y subirlo a Actions, el ganador cancela la otra ejecución por su identificador, incluso si sigue en cola. Si ambas terminan juntas, el bloqueo de publicación conserva un solo ZIP. Los Mac tienen acceso de lectura al repositorio. Solo los trabajos breves que inician o cancelan ejecuciones tienen `actions: write`.

Para reproducir la configuración en otro repositorio, crea el entorno `puerto-arm64-5min` en **Settings → Environments**, activa **Wait timer** y guarda **5** minutos. El flujo usa `deployment: false` para aplicar la espera sin registrar un despliegue.

Si otro workflow crea el release con [`GITHUB_TOKEN`](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow#triggering-a-workflow-from-a-workflow), inicia **Publicar Puerto** con `workflow_dispatch` después de publicarlo.

### Recuperar una publicación

- Si el fallo es temporal, abre la ejecución en Actions y elige **Re-run jobs → Re-run failed jobs**. Conserva los paquetes correctos. Los artefactos de compilación se guardan en Actions durante 30 días.
- Si faltan descargas o se interrumpió la publicación, abre [Publicar Puerto](https://github.com/spcanales/Puerto/actions/workflows/release.yml) → **Run workflow**. Elige `main`, escribe el tag exacto del release, selecciona `recover` y deja `all`. También puedes elegir un destino de la tabla. Se compilan solo los paquetes ausentes y se regenera el índice de sumas si hace falta.
- Para pedir el respaldo de inmediato, ejecuta `recover` con el destino `macos-arm64-cross` desde `main`. Si el ZIP ARM64 ya se publicó, se conserva.
- Para probar la compilación, elige `test` para generar artefactos sin modificar el release. Si el fallo está en el código de Puerto, publica la corrección con otra etiqueta. La recuperación siempre usa el código del tag original.

Con GitHub CLI, este comando recupera los paquetes pendientes de v0.14.0.

```sh
gh workflow run release.yml --repo spcanales/Puerto --ref main \
  -f tag=v0.14.0 -f mode=recover -f target=all
```

## Compilación local

### Windows

Usa Node.js 22, Rust estable con la cadena MSVC de tu arquitectura, WebView2 y las herramientas de Visual Studio para desarrollo de escritorio con C++ y el SDK de Windows. Para ARM64 instala también las herramientas de compilación de C++ para ARM64. Ejecuta en PowerShell desde la raíz del repositorio.

```powershell
npm ci
npm run tauri -- build --bundles nsis -- --locked
```

El instalador se genera en `src-tauri/target/release/bundle/nsis/`. El flujo [Puerto para Windows](https://github.com/spcanales/Puerto/actions/workflows/windows.yml) genera ambos instaladores en equipos de la arquitectura correspondiente. Comprueba la instalación, la arquitectura del ejecutable, el inicio y cierre de PowerShell, la desinstalación, el acceso al Administrador de credenciales y las conexiones SSH y SFTP con un servidor temporal.

### Debian 12

Con Rust estable (1.93 o superior), Node.js 22 actualizado y npm, ejecuta en la raíz del proyecto.

```sh
sudo apt update
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libsqlite3-dev libbsd-dev libsecret-tools openssh-client openssh-sftp-server
npm ci
npm run tauri -- build --bundles deb -- --locked
npm test
```

El paquete aparece en `src-tauri/target/release/bundle/deb/`. Para generar ambas arquitecturas, ejecuta el flujo manual **Puerto para Debian** en GitHub Actions. Cada ejecutor usa Debian 12 en su arquitectura nativa y comprueba la instalación, el arranque de una terminal, el llavero, SSH y SFTP antes de entregar el paquete.

### macOS

En un Mac con las herramientas de Xcode, Node.js 24 y Rust 1.93.1 o compatible, ejecuta estos comandos en la raíz del repositorio.

```sh
npm ci
npm test
npm run tauri -- build --bundles app --no-sign
codesign --force --sign - src-tauri/target/release/bundle/macos/Puerto.app
codesign --verify --deep --strict src-tauri/target/release/bundle/macos/Puerto.app
```

El flujo de macOS ajusta la etiqueta de Preferencias con `VITE_PUERTO_ARCH` según la arquitectura del equipo de compilación.

El paquete tiene firma local ad hoc. Para desarrollo usa `npm run tauri -- dev`.

## Alcance

El explorador utiliza russh-sftp sobre un canal de la sesión SSH activa. Admite operaciones individuales y en lote con archivos y carpetas. Las operaciones recursivas no siguen enlaces simbólicos. Al descargar o eliminar una carpeta con archivos especiales o nombres no admitidos, Puerto detiene la operación sobre esa carpeta. La aplicación incluye una redirección local por perfil.

## Pruebas adicionales

En Windows, `python tests/windows_ssh.py` prueba la verificación de la huella, el inicio de sesión y las transferencias en dos canales SFTP. En macOS y Linux, `python3 tests/ssh_local.py` verifica el acceso por contraseña con un servidor temporal en 127.0.0.1. Usa `python3 tests/sftp_local.py` para probar la creación de carpetas, las transferencias recursivas, los contadores, el cambio de nombre, la edición, el borrado y el cierre de la sesión SSH local. Estas pruebas requieren AsyncSSH y usan claves efímeras.

Para comprobar el Llavero, `cargo test --manifest-path src-tauri/Cargo.toml --release --features custom-protocol keychain_round_trip -- --ignored` crea y elimina una entrada de prueba.

## Créditos y licencias

Puerto se distribuye bajo la [licencia MIT](LICENSE) de Sergio Parada.

Gracias a **ZHAO Xudong** y a la comunidad de [Electerm](https://github.com/electerm/electerm). Puerto incorpora en [`src/electerm/`](src/electerm/) los archivos `theme-defaults.js`, `parse-bookmark-import.js` y `validate-import-ids.js` de la [revisión 818b856 de Electerm](https://github.com/electerm/electerm/tree/818b85692ace41b660c1b68362f1fd5d110f22ac/src/client/common). Puerto adapta `uid.js` para generar identificadores mediante Web Crypto.

El [aviso de copyright y el texto completo de la licencia MIT de Electerm](licenses/Electerm.txt) se conservan en el repositorio y se incluyen en los recursos de la aplicación junto con las [licencias de terceros](licenses/).

En **Preferencias → Acerca de** puedes consultar los créditos y la licencia completa de Electerm. En macOS también verás los créditos en **Puerto → Acerca de Puerto**.
