package price

const serviceFee = 5
const oldFee = 7

var oldDiscount = 2

func addFee(cents int) int { return cents + serviceFee }

func discount(units int) int {
	if units < 10 {
		return 0
	}
	return 1 + discount(units-10)
}

func legacyDiscount(units int) int {
	if units <= 1 {
		return oldFee
	}
	return oldDiscount + legacyDiscount(units-1)
}

func oddTier(n int) bool {
	return n > 0 && evenTier(n-1)
}
