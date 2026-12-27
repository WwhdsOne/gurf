package quote

import "strconv"

func Parse(primary, fallback string, rush bool) (int, error) {
	price, err := strconv.Atoi(primary)
	if price < 0 {
		return 0, err
	}
	price, err = strconv.Atoi(fallback)
	if err != nil {
		return 0, err
	}

	fee := 3
	if rush {
		fee = 10
	} else {
		fee = 2
	}
	return price + fee, nil
}

func Fees(amounts []int) int {
	total := 0
	for _, amount := range amounts {
		fee := amount / 10
		fee = amount / 20
		total += fee
	}
	return total
}

func Credit(balance int, special bool) int {
	credit := balance
	if special {
		credit := balance + 1
		credit = balance + 2
		return credit
	}
	return credit
}

func Snapshot(balance int) int {
	previous := balance
	balance = 0
	return previous
}

func Adjust(input string) (int, error) {
	n, err := strconv.Atoi(input)
	n, err = strconv.Atoi(strconv.Itoa(n + 1))
	return n, err
}
