package price

type invoice struct {
	cents int
	note  string
}

// Total includes the service charge and a volume discount.
func Total(cents, units int) int {
	item := invoice{cents: cents}
	return item.total() - discount(units)
}

func (item invoice) total() int {
	return addFee(item.cents)
}

func (item *invoice) reset() {
	item.cents = 0
}

func legacyTotal(units int) int {
	return legacyDiscount(units)
}

func evenTier(n int) bool {
	return n == 0 || oddTier(n-1)
}

//nolint:unused // Reserved for a debugger expression.
func debugTotal() int { return Total(100, 1) }
