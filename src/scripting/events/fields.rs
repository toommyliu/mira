// AUTO-GENERATED FILE. DO NOT EDIT.
event_fields! {
    "monMapId" => MonMapId(MonMapId), PartialEq::eq, mon_map_id in [MonsterDeath, MonsterRespawn, CounterAttackStart, CounterAttackStop];
    "itemId" => ItemId(i32), PartialEq::eq, item_id in [ItemDrop, ItemAdded];
    "name" => Name(String), same_name, name in [ItemDrop, AuraAdded, AuraRemoved, ItemAdded, QuestCompleted];
    "quantity" => Quantity(i32), PartialEq::eq, quantity in [ItemDrop, ItemAdded];
    "username" => Username(String), same_name, username in [Afk, CellChanged, PlayerJoined, PlayerLeft, PlayerState];
    "self" => IsSelf(bool), PartialEq::eq, is_self in [Afk, CellChanged, PlayerJoined, PlayerLeft, PlayerState, AuraAdded, AuraRemoved];
    "afk" => Afk(bool), PartialEq::eq, afk in [Afk];
    "zone" => Zone(String), PartialEq::eq, zone in [Zone];
    "map" => Map(String), same_name, map in [MapJoined];
    "cell" => Cell(String), same_name, cell in [CellChanged];
    "pad" => Pad(String), same_name, pad in [CellChanged];
    "state" => State(State), PartialEq::eq, state in [PlayerState];
    "targetType" => TargetType(TargetType), PartialEq::eq, target_type in [AuraAdded, AuraRemoved];
    "targetId" => TargetId(i32), PartialEq::eq, target_id in [AuraAdded, AuraRemoved];
    "duration" => OptionalDuration(Option<f64>), PartialEq::eq, duration in [AuraAdded];
    "icon" => OptionalIcon(Option<String>), PartialEq::eq, icon in [AuraAdded];
    "text" => Text(String), PartialEq::eq, text in [Message];
    "monMapId" => OptionalMonMapId(Option<MonMapId>), PartialEq::eq, mon_map_id in [Message];
    "temp" => Temp(bool), PartialEq::eq, temp in [ItemAdded];
    "questId" => QuestId(i32), PartialEq::eq, quest_id in [QuestCompleted];
}
