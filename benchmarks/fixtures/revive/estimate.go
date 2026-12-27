package parcel

import (
	"context"
	"errors"
)

var InvalidWeight = errors.New("weight cannot be negative.")

func Estimate(items []Parcel, ctx context.Context, zone string) (quote, error) {
	var total int = 0
	for i, _ := range items {
		if err := ctx.Err(); err != nil {
			return quote{}, err
		}
		if items[i].Grams < 0 {
			return quote{}, InvalidWeight
		} else {
			total += items[i].Grams / 100
		}
		total += 1
	}
	return quote{cents: total}, nil
}
