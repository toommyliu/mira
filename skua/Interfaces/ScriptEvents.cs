using Skua.Core.Models.Items;

namespace Skua.Core.Interfaces;

public interface IScriptEvent
{
    event ScriptStoppingHandler ScriptStopping;
    event LogoutEventHandler Logout;
    event ReloginTriggeredEventHandler ReloginTriggered;
    event AFKEventHandler PlayerAFK;
    event ExtensionPacketEventHandler ExtensionPacketReceived;

    event MapChangedEventHandler MapChanged;
    event CellChangedEventHandler CellChanged;
    event RunToAreaHandler RunToArea;
    event QuestAcceptedEventHandler QuestAccepted;
    event QuestTurnInEventHandler QuestTurnedIn;
    event PlayerDeathEventHandler PlayerDeath;
    event MonsterKilledEventHandler MonsterKilled;
    event CounterAttackHandler CounterAttack;

    event ItemDroppedHandler ItemDropped;
    event ItemAddedToBankHandler ItemAddedToBank;
    event TryBuyItemHandler TryBuyItem;
    event ItemBoughtHandler ItemBought;
    event ItemSoldHandler ItemSold;

    void ClearHandlers();
}

public delegate bool ScriptStoppingHandler(Exception? exception);
public delegate void LogoutEventHandler();
public delegate void ReloginTriggeredEventHandler(bool wasKicked);
public delegate void AFKEventHandler();
public delegate void ExtensionPacketEventHandler(dynamic packet);
public delegate void PacketEventHandler(string packet);

public delegate void MapChangedEventHandler(string map);
public delegate void CellChangedEventHandler(string map, string cell, string pad);
public delegate void RunToAreaHandler(string zone);
public delegate void QuestAcceptedEventHandler(int questId);
public delegate void QuestTurnInEventHandler(int questId);
public delegate void PlayerDeathEventHandler();
public delegate void MonsterKilledEventHandler(int mapId);
public delegate void CounterAttackHandler(bool faded);

public delegate void ItemDroppedHandler(ItemBase item, bool addedToInv, int quantityNow);
public delegate void ItemAddedToBankHandler(ItemBase item, int quantityNow);
public delegate void TryBuyItemHandler(int shopId, int itemId, int shopItemId);
public delegate void ItemBoughtHandler(int CharItemID);
public delegate void ItemSoldHandler(int CharItemID, int QuantitySold, int CurrentQuantity, int Cost, bool IsAC);
