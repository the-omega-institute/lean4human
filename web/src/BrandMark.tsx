// The Lean4Human seal: a chamfered octagon (the frozen claim) holding a
// turnstile ⊢ (Lean derives the goal) that ends in an assayed diamond.
// Same geometry as web/public/favicon.svg.
export function BrandMark({ size = 28, className = 'brand-mark' }: { size?: number; className?: string }) {
  return <svg className={className} width={size} height={size} viewBox="0 0 32 32" aria-hidden="true" focusable="false">
    <path d="M9.5 1.5h13l8 8v13l-8 8h-13l-8-8v-13z" fill="var(--bg)" stroke="var(--accent)" strokeWidth="2" />
    <path d="M10.6 4.6h10.8l6 6v10.8l-6 6H10.6l-6-6V10.6z" fill="none" stroke="var(--text-accent)" strokeOpacity=".28" strokeWidth=".75" />
    <path d="M8.6 9.5v13M8.6 16H17" fill="none" stroke="var(--text-accent)" strokeWidth="2.6" strokeLinecap="square" />
    <path d="M21 12.2l3.8 3.8-3.8 3.8-3.8-3.8z" fill="var(--text-accent)" />
  </svg>
}
