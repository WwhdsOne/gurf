package shipment

type Stage uint8

const (
	Queued Stage = iota
	Sent
	Received
	Delivered       = Received
	Reserved  Stage = 9
)

//exhaustive:enforce
var Labels = map[Stage]string{Queued: "waiting", Sent: "in transit"}

var Informal = map[Stage]string{Sent: "gone"}

func Ready(s Stage) bool {
	switch s {
	case Queued:
		return false
	default:
		return true
	}
}

func Finished(s Stage) bool {
	switch s {
	case Queued, Sent:
		return false
	case Delivered:
		return true
	}
	return false
}
