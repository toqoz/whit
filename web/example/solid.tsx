import { render } from '@solidjs/web'
import { createSignal, Show } from 'solid-js'
import { observe } from '../whit-solid.js'
import { dollars, type Product } from './product.js'

function Total(props: { cents: number }) {
  return <output>Total: {dollars(props.cents)}</output>
}

function ProductView(props: { product: Product }) {
  const item = observe(() => props.product)
  const [expanded, setExpanded] = createSignal(false)

  return <>
    Tea × {item().quantity}{' '}
    <button onClick={() => props.product.adjust(-1)}>Remove</button>{' '}
    <button onClick={() => props.product.adjust(1)}>Add</button>{' '}
    <button aria-expanded={expanded() ? 'true' : 'false'}
      onClick={() => setExpanded(on => !on)}>Details</button>{' '}
    <Show when={expanded()}><Total cents={item().subtotal} /></Show>
  </>
}

export function mount(product: Product, root: HTMLElement) {
  render(() => <ProductView product={product} />, root)
}
