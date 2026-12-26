// Money while a person types. src/calc.rs does the same sums; calc.cases.json keeps the two equal.
const calc = (() => {
  const clean = (v) => Math.round(v * 10000) / 10000
  const unitCost = (price, extra, local, intl, rate) => clean((price + extra + local) * rate + intl)
  const roundUp = (v, unit) => clean(Math.ceil(v / unit - 1e-6) * unit)
  const priceFor = (cost, p, fee) => roundUp(Math.max(cost * p.times, (cost + p.floor) / Math.max(1 - fee / 100, 0.01)), p.unit)
  const margin = (price, cost, fee) => clean(price - cost - price * fee / 100)
  return { unitCost, roundUp, priceFor, margin }
})()
