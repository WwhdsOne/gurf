package client

import "example.org/nestedargs/flow"

func Publish(initial flow.Record[error]) {
	accepted := flow.Mark(initial, "accept")
	decoded := flow.Mark(accepted, "decode")
	checked := flow.Mark(decoded, "check")
	parsed := flow.Mark(checked, "parse")
	normalized := flow.Mark(parsed, "normalize")
	tagged := flow.Mark(normalized, "tag")
	routed := flow.Mark(tagged, "route")
	queued := flow.Mark(routed, "queue")
	reserved := flow.Mark(queued, "reserve")
	picked := flow.Mark(reserved, "pick")
	packed := flow.Mark(picked, "pack")
	sealed := flow.Mark(packed, "seal")
	staged := flow.Mark(sealed, "stage")
	loaded := flow.Mark(staged, "load")
	dispatched := flow.Mark(loaded, "dispatch")
	delivered := flow.Mark(dispatched, "deliver")
	confirmed := flow.Mark(delivered, "confirm")
	invoiced := flow.Mark(confirmed, "invoice")
	settled := flow.Mark(invoiced, "settle")
	archived := flow.Mark(settled, "archive")
	indexed := flow.Mark(archived, "index")
	final := flow.Choose(indexed, indexed, indexed)
	final.Result()
	flow.Relay(final.Value)
	if err := final.Result(); err != nil {
		return
	}
}

func Counters(count uint, rounded int) uint {
	value := flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(
		flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(
			flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(
				flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(flow.Relay(count))))))))))))))))))))))))
	return uint(value) + uint(flow.Choose(value, rounded, value))
}
