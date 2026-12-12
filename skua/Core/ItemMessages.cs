using Skua.Core.Models.Items;
using Skua.Core.Models.Shops;

namespace Skua.Core.Messaging;

public sealed record ItemDroppedMessage(ItemBase Item, bool AddedToInv = false, int QuantityNow = 0);
public sealed record ItemPickedUpMessage(int ItemID);
public sealed record BankLoadedMessage;
public sealed record ItemAddedToBankMessage(ItemBase Item, int QuantityNow);

public sealed record ShopLoadedMessage(ShopInfo Info);
public sealed record TryBuyItemMessage(int ShopID, int ItemID, int ShopItemID);
public sealed record ItemBoughtMessage(int CharItemID);
public sealed record ItemSoldMessage(int CharItemID, int QuantitySold, int CurrentQuantity, int Cost, bool IsAC);
