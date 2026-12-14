# NORTH — ADDENDUM: GENERIC-FIRST DESIGN AND ZERO DYNAMIC JSON

Este addendum tiene precedencia sobre todas las disposiciones anteriores relacionadas con JSON dinámico, serialización, payloads, extensibilidad y contratos de operaciones.

## 151. Prohibición de JSON dinámico

Queda prohibido utilizar en código propio de producción de North:

- `serde_json::Value`.
- `serde_json::Map`.
- `serde_json::json!`.
- `serde_json::from_value`.
- `serde_json::to_value`.
- Objetos dinámicos equivalentes.
- Árboles JSON genéricos propios.
- Mapas arbitrarios utilizados para sustituir estructuras tipadas.
- Metadata genérica como escape del sistema de tipos.

No inventes un equivalente de `Value` con otro nombre.

No introduzcas una estructura dinámica universal para representar operaciones, argumentos, resultados, eventos, interacciones, estado o configuración.

Que una estructura sea desconocida para el core en tiempo de compilación no significa que sea desconocida para su implementación concreta.

Precisamente para resolver este problema existen generics, associated types, traits y mecanismos legítimos de composición.

La prohibición se aplica al diseño y código propio de North. Las dependencias existentes pueden utilizar representaciones dinámicas internamente o exponerlas en sus contratos públicos. Cuando esto ocurra, confina la integración a la frontera correspondiente y no propagues esa representación por North.

No reimplementes Norte SDK, RAEP o ICR para eliminar detalles internos de sus implementaciones.

## 152. Generic-first design

Antes de introducir cualquier representación dinámica, evalúa obligatoriamente:

1. Tipos concretos.
2. Generics.
3. Associated types.
4. Trait bounds.
5. Composición de traits.
6. Enums para alternativas cerradas.
7. Despacho estático.
8. Despacho dinámico limitado a fronteras heterogéneas.

La extensibilidad debe conseguirse abstrayendo el comportamiento y los contratos, no destruyendo la información de tipos.

No diseñes APIs como:

```rust
trait Tool {
    async fn execute(
        &self,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, String>;
}
```

Eso no es una API fuertemente tipada. Es una API de transformación de documentos JSON.

Una alternativa conceptual es:

```rust
pub trait Operation {
    type Input;
    type Output;
    type Error: std::error::Error;

    async fn invoke(
        &self,
        input: Self::Input,
    ) -> Result<Self::Output, Self::Error>;
}
```

El ejemplo representa un principio de diseño, no una firma definitiva aprobada.

Antes de consolidar el contrato real, resuelve sus requisitos de concurrencia, autoridad, cancelación, lifetimes y representación de futures.

## 153. Generics frente a associated types

Utiliza associated types cuando una implementación determine naturalmente sus tipos de entrada, salida y error.

Utiliza parámetros genéricos cuando un mismo contrato o implementación deba operar sobre múltiples tipos.

Por ejemplo:

```rust
pub trait Handler<Input> {
    type Output;
    type Error;

    async fn handle(
        &self,
        input: Input,
    ) -> Result<Self::Output, Self::Error>;
}
```

No utilices exclusivamente associated types o exclusivamente parámetros genéricos por preferencia estética.

Selecciona la representación que corresponda a la semántica del contrato.

No introduzcas type erasure cuando los generics puedan conservar toda la información necesaria.

## 154. Argumentos de herramientas

Los argumentos de una herramienta pertenecen al contrato de esa herramienta.

Cada implementación define sus propios tipos concretos.

Ejemplo conceptual:

```rust
pub struct ReadArguments {
    path: ResourcePath,
    range: ReadRange,
}

pub struct SearchArguments {
    query: SearchQuery,
    limit: ResultLimit,
}
```

North no necesita conocer estas estructuras para proporcionar infraestructura de invocación.

No debe existir un enum central que contenga todas las herramientas posibles.

No debe existir un registro de nombres que obligue al core a interpretar los argumentos de cada herramienta.

La implementación concreta conoce:

- El tipo de entrada.
- El tipo de salida.
- Sus errores.
- Sus invariantes.
- Sus restricciones.
- Su comportamiento.

North conoce el contrato de ejecución y las garantías que debe aplicar.

Los ejemplos anteriores son exclusivamente ilustrativos. No autorizan implementar herramientas de lectura, búsqueda o ningún plugin durante esta campaña.

## 155. Validación mediante tipos

Cuando los argumentos tengan restricciones, represéntalas mediante sus tipos.

No hagas esto:

```rust
pub struct SearchArguments {
    query: String,
    limit: usize,
}
```

Cuando el dominio necesita una consulta no vacía y un límite validado, utiliza tipos apropiados:

```rust
pub struct SearchArguments {
    query: SearchQuery,
    limit: ResultLimit,
}
```

Los constructores de esos tipos deben establecer sus invariantes.

Un esquema JSON puede describir las restricciones a un consumidor externo, pero no sustituye el enforcement del tipo Rust.

No permitas que Deserialize evite las validaciones de construcción.

No repitas validaciones estructurales después de obtener un tipo válido.

## 156. Registro heterogéneo sin destruir tipos

Un registro puede necesitar almacenar implementaciones cuyos tipos concretos sean diferentes.

Este problema debe resolverse en la frontera de registro y dispatch.

No debe resolverse obligando a todas las implementaciones a recibir y devolver Value.

Investiga un diseño con:

- Contrato genérico o associated types.
- Registro de implementaciones concretas.
- Adapter heterogéneo cuando sea necesario.
- Deserialización directa al tipo concreto.
- Invocación tipada.
- Serialización del resultado únicamente cuando deba cruzar una frontera externa.

El mecanismo de borrado de tipos, cuando sea imprescindible, debe permanecer localizado.

El contrato semántico de una operación conserva sus tipos.

La representación dinámica necesaria para almacenar implementaciones heterogéneas no debe propagarse a la implementación de esas operaciones.

No intentes utilizar `dyn Operation` indiscriminadamente cuando sus associated types o métodos async impidan la compatibilidad dinámica.

Resuelve correctamente esa frontera mediante un adapter específico, una representación apropiada de futures y bounds explícitos.

No construyas otro sistema universal de type erasure si los mecanismos de Rust y las dependencias existentes son suficientes.

## 157. Deserialización directa

Cuando una operación recibe JSON desde una frontera externa, deserializa directamente al tipo que posee su implementación.

Por ejemplo:

```rust
fn decode<T>(
    payload: &[u8],
) -> Result<T, serde_json::Error>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_slice(payload)
}
```

No hagas:

```text
Bytes
  -> Value
  -> Dynamic arguments
  -> Intermediate DTO
  -> Concrete arguments
```

La trayectoria deseable es:

```text
External payload
  -> Concrete validated input
  -> Typed operation
  -> Concrete output
  -> External representation, if required
```

Si la frontera upstream ya entrega Value, utiliza el contrato efectivo disponible para convertirlo al tipo concreto tan pronto como sea posible, sin convertir Value en una API propia de North.

No realices roundtrips de serialización innecesarios.

## 158. Payloads opacos

Cuando North solamente tenga que transportar o conservar datos cuya semántica pertenece a otra entidad, no debe interpretarlos arbitrariamente.

Investiga representaciones opacas, acotadas y tipadas para esa responsabilidad.

RawValue, bytes o representaciones equivalentes pueden ser apropiadas en fronteras concretas, pero no son automáticamente parte del dominio.

Cada payload opaco necesita:

- Propietario semántico.
- Tipo específico.
- Formato definido.
- Límites de recursos.
- Lifecycle.
- Reglas de validación.
- Reglas de acceso.
- Comportamiento ante datos inválidos.

Un payload opaco no es un contenedor universal de estado.

No utilices RawValue para esconder datos cuya estructura North debería conocer.

No sustituyas Value por Bytes y continúes realizando programación dinámicamente tipada.

## 159. Serde es un adapter, no una obligación del dominio

No impongas Serialize y Deserialize como supertraits de todas las operaciones, extensiones o contratos fundamentales.

Ejemplo de restricción que requiere justificación:

```rust
pub trait Operation {
    type Input: Serialize + DeserializeOwned;
    type Output: Serialize + DeserializeOwned;
}
```

Una operación utilizada exclusivamente mediante composición interna podría no necesitar serialización.

Los bounds de serialización deben introducirse en la frontera que realmente los necesita.

Por ejemplo, un adapter de exposición JSON puede requerir que la entrada implemente DeserializeOwned y la salida implemente Serialize.

La operación fundamental no debe asumir automáticamente que existe JSON, RAEP, almacenamiento o una conexión remota.

No obligues a serializar datos entre consumidores internos que pueden intercambiar tipos Rust directamente.

Esto también aplica a schemars: los requisitos de generación de esquemas pertenecen a la frontera que expone contratos estructurados.

## 160. Schemas derivados de tipos

Los esquemas de argumentos, resultados, configuración e interacciones deben derivarse del contrato tipado cuando sea posible.

No mantengas dos fuentes de verdad:

- Una estructura Rust.
- Un esquema JSON escrito manualmente que supuestamente la representa.

La definición tipada debe ser autoritativa.

La generación de schemas debe reutilizar mecanismos existentes.

Comprueba que:

- Los esquemas describen correctamente los datos aceptados.
- La deserialización conserva invariantes.
- Los discriminadores coinciden con la representación real.
- Las restricciones de tamaño y formato se aplican.
- Los datos rechazados por el contrato no se convierten en entradas válidas mediante otra ruta.

No introduzcas serde ni schemars en tipos que no participan en esas fronteras.

## 161. Aplicación transversal

Generic-first design no se limita a herramientas.

Audita las siguientes familias bajo los mismos principios:

| Familia | Principio |
|---|---|
| Operations | Inputs y outputs tipados |
| Layers | Contratos composables y continuaciones tipadas |
| Strategies | Comportamiento sustituible mediante traits |
| Storage | Contratos agnósticos con semántica explícita |
| Resources | Identidades y contenidos tipados |
| Events | Semántica conocida mediante tipos concretos |
| Interactions | Solicitudes y respuestas específicas |
| Configuration | Estructuras validadas |
| Errors | Categorías y causas preservadas |
| Queries | Criterios y resultados tipados |
| State | Transiciones e invariantes explícitas |
| Observations | Datos y unidades conocidos |
| Inference | Tipos efectivos de Norte SDK |

Para cada frontera, determina dónde necesita genericidad, dónde necesita despacho dinámico y dónde debe mantener tipos concretos.

No diseñes un sistema genérico universal para todas ellas.

La reutilización debe derivar de responsabilidades realmente compartidas.

## 162. Composición tipada de layers

Las layers deben conservar la semántica de las operaciones que interceptan.

No implementes middleware como una sucesión de transformaciones Value -> Value.

Investiga composición genérica capaz de preservar:

- Entrada.
- Salida.
- Errores.
- Continuación.
- Autoridad.
- Ownership.
- Cancelación.

Una layer debe poder transformar o interceptar un contrato sin obligar a convertir toda la ejecución en un objeto dinámico.

No introduzcas un RuntimeContext universal con mapas de valores arbitrarios para intercambiar información entre layers.

Cuando una layer necesita una dependencia o capacidad, debe recibir un contrato explícito.

Revisa los mecanismos efectivos de Layer y Continuation de Norte SDK antes de introducir equivalentes.

## 163. No convertir generic-first en generic-everything

El objetivo no es maximizar la cantidad de parámetros genéricos.

Es conservar información de tipos y reducir complejidad.

No introduzcas:

- Traits con decenas de parámetros.
- Bounds innecesarios.
- Generics que atraviesan todo el workspace por una decisión local.
- Abstracciones que requieren múltiples wrappers para utilizarse.
- Associated types sin responsabilidad semántica.
- Lifetimes artificiales.
- Monomorfización excesiva sin beneficio.
- PhantomData ceremonial.
- Sistemas de tipos propios encima del sistema de tipos de Rust.

Utiliza generics donde representan variabilidad legítima.

Utiliza tipos concretos cuando la semántica es fija.

Utiliza dynamic dispatch cuando realmente existe selección heterogénea en runtime.

La arquitectura debe ser fuertemente tipada y sencilla, no una exhibición de metaprogramación.

## 164. Enforcement automático

Incorpora comprobaciones que impidan introducir JSON dinámico en código propio de producción.

Investiga lints como disallowed_types, disallowed_methods y las comprobaciones estructurales correspondientes.

La política debe detectar:

- Imports directos.
- Imports renombrados.
- Type aliases que ocultan Value.
- Conversiones innecesarias hacia Value.
- Macros de construcción de JSON dinámico.
- Tipos equivalentes introducidos como evasión.
- Interfaces públicas que exponen representaciones dinámicas sin justificación.

Los contratos upstream que necesariamente expongan estas representaciones deben quedar confinados a adaptadores identificados explícitamente.

No utilices una prohibición textual ingenua que pueda evadirse cambiando un import.

No afirmes que Clippy o un script pueden demostrar por sí solos toda la semántica del diseño.

Complementa el enforcement automático con revisión de contratos públicos.

## 165. Evidencia de aceptación

Demuestra mediante fixtures de prueba que:

1. Dos operaciones con tipos de entrada y salida diferentes pueden registrarse y ejecutarse.
2. Una tercera implementación puede incorporarse sin modificar el core.
3. Los argumentos inválidos son rechazados.
4. Los argumentos de una operación no pueden utilizarse accidentalmente como argumentos de otra.
5. Los consumidores internos pueden utilizar tipos concretos sin serialización.
6. La exposición externa no exige modificar las implementaciones concretas.
7. El registry heterogéneo no obliga a perder el tipado de las operaciones.
8. Los errores conservan las categorías necesarias.
9. La autorización permanece bajo control del runtime.
10. El mecanismo no requiere Value como representación propia de North.

No implementes plugins de producto para demostrar estas propiedades.

Utiliza fixtures pequeñas, independientes y deliberadamente diferentes.

## 166. Mandato final

Antes de aceptar una abstracción dinámica, demuestra por qué no puede resolverse mediante el sistema de tipos existente de Rust.

No justifiques Value diciendo que North es extensible.

La extensibilidad es precisamente una razón para diseñar mejores traits, contratos genéricos y mecanismos de composición.

**North abstrae comportamientos, no borra tipos.**

El compilador debe garantizar todo aquello que razonablemente pueda garantizarse durante compilación.

Las fronteras dinámicas deben ser mínimas, explícitas, justificadas y localizadas.

No estamos construyendo un runtime de objetos JSON. Estamos construyendo infraestructura Rust fuertemente tipada.
