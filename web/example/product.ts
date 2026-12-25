import { snapshotSource } from '../whit-web.js'

interface ProductExports {
  adjust(by: number): void
  sequence(): bigint
  quantity(): number
  subtotal(): number
}

/** The Rust product. Views read its snapshots and call its actions. */
export type Product = ReturnType<typeof product>

function product(rust: ProductExports) {
  // The calls are synchronous on one thread. Rendering reads only the JS snapshot.
  const read = () => Object.freeze({
    sequence: rust.sequence(),
    quantity: rust.quantity(),
    subtotal: rust.subtotal()
  })
  const { source, accept } = snapshotSource(read(), s => s.sequence)
  return {
    ...source,
    adjust(by: number) {
      rust.adjust(by)
      accept(read())
    }
  }
}

export async function openProduct(wasm: string) {
  const { instance } = await WebAssembly.instantiateStreaming(fetch(wasm))
  return product(instance.exports as unknown as ProductExports)
}

export function dollars(cents: number) {
  return `$${(cents / 100).toFixed(2)}`
}
