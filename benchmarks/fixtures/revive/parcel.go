// Package parcel estimates shipping costs for a basket of parcels.
package parcel

// Parcel identifies a shipment and its weight in grams.
type Parcel struct {
	OrderId string
	Grams   int
}

type quote struct {
	cents int
}

// Cents returns the cost in cents.
func (q quote) Cents() int { return q.cents }
