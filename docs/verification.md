# Instalación local y mediciones reproducibles

Estos procedimientos complementan `sh scripts/verify.sh`, no sustituyen
la revisión independiente ni los checks del SHA integrado.

## Instalación desde el árbol Git

En Linux, con el toolchain y las dependencias bloqueadas ya presentes en
la caché de Cargo:

```sh
sh scripts/check_install.sh <commit>
```

La comprobación extrae sólo archivos versionados. Compila desde ese árbol
sin repo vecino ni credenciales de GitHub en el entorno del proceso, instala
`north` y `northd` en el mismo prefijo temporal, y ejercita esos dos
ejecutables con selección explícita, ICR y estado local. Borra el material
temporal al terminar. La prueba de estado usa además un directorio temporal bajo un
HOME privado. El daemon y la CLI se comprueban juntos: el comando
foreground encuentra el daemon instalado a su lado.

Esto no prueba bootstrap de una caché vacía ni elimina la necesidad
de obtener el ICR privado por una vía autorizada. Tampoco es un artefacto
de publicación: usa un build de prueba, Linux, una caché local y un
proveedor simulado. Distribución, inventario de licencias y plataformas
adicionales quedan como gates independientes.

## Medición serial del CLI y daemon

Construye antes de medir y registra el commit, la configuración y el perfil.
No midas simultáneamente con builds, otras pruebas o actividad de disco que
distorsione la muestra. Ambos procesos hablan con un proveedor SSE local.

```sh
cargo build --release --workspace --locked
python3 tests/benchmark_foreground.py --samples 100 --delay-ms 0
python3 tests/benchmark_foreground.py --samples 100 --delay-ms 50
```

El objetivo de variar la espera es distinguir la latencia introducida por
el proveedor simulado, no deducir un coste de North restando percentiles.
Los intervalos brutos son: inicio de la CLI a recepción del POST, del POST
hasta justo antes de escribir el primer texto, de ese instante al primer
stdout, y desde antes de escribir el bloque SSE final hasta que el padre
observa la salida de la CLI. El total y TTFT se registran
separadamente. El primer intervalo mezcla proceso, RAEP, admisión, escritura
y SDK; no permite asignar una cifra a cada parte.

El informe JSON incluye hashes de ejecutables y lock, plataforma y origen de
muestra, memoria pico del daemon, tamaño e integridad del SQLite, errores y
denominadores, y percentiles nearest-rank separados por fase. Una ejecución
fría reinicia daemon y base, no la caché del sistema; cada muestra caliente
todavía inicia otra CLI y conexión. Las tasas se basan en tiempo acumulado
de llamadas seriales exitosas. No equivalen a throughput bajo saturación.
Para reproducir un fallo, empieza con `--samples 2 --target target/debug`
después de `cargo build --workspace --locked`. La prueba no manda datos a un
proveedor real, no estima coste monetario, y no acredita carga concurrente ni
recuperación bajo saturación. Para esas afirmaciones hacen falta otros testigos.

## Admisión bajo saturación (W17 parcial)

```sh
cargo build --workspace --locked
python3 -B tests/saturation_foreground.py --target target/debug
```

El fixture bloquea el proveedor SSE local después de recibir ambas
solicitudes, sin emitir bytes de respuesta. Con dos plazas ocupadas, la
tercera CLI debe salir sin texto antes de liberar el proveedor. Al
liberarlo, ambas completan y una cuarta solicitud sigue progresando en el
mismo daemon. Hay tres POST y tres ejecuciones SQLite completadas, no
cuatro. El status del tercero es el error RAEP genérico `BackendFailure`,
no una categoría propia de saturación. Es una comprobación de capacidad y
progreso de este corte en Linux; no mide un límite de throughput, fairness,
memoria concurrente o recuperación después de un fallo.
