using Mira.Skua.Bot;

namespace Mira.Skua.Tests;

public class HouseTests
{
    private const string Chair = """[{"ItemID":7,"CharItemID":23,"sName":"Chair","iQty":1,"bHouse":1}]""";

    [Theory]
    [InlineData(0, 1, false)]
    [InlineData(1, 1, false)]
    [InlineData(3, 2, true)]
    public void A_house_transfer_retries_until_the_item_leaves_or_the_budget_runs_out(int tries, int expected, bool success)
    {
        var attempts = 0;
        var game = new Offline((key, request) =>
        {
            if (key == "packets.sendToServer")
            {
                Assert.Equal("%xt%zm%bankFromInv%12%7%23%", request["packet"]?.ToString());
                attempts++;
            }
            return key switch
            {
                "flash.getGameObject:world.curRoom" => 12,
                "player.state" => "idle",
                _ => attempts < 2 ? Chair : "[]",
            };
        });
        var bot = game.Bot();
        bot.Options.MaximumTries = tries;
        bot.Options.ActionDelay = 0;
        bot.Wait.WAIT_SLEEP = 0;
        bot.Wait.OverrideTimeout = true;
        bot.Wait.ItemActionTimeout = 1;

        Assert.Equal(success, bot.House.EnsureToBank("chair"));
        Assert.Equal(expected, attempts);
        Assert.Equal(success ? 15 : 10, game.Calls.Count);
    }

    [Fact]
    public void A_stopped_script_does_not_retry_a_house_transfer()
    {
        MiraBot? bot = null;
        var game = new Offline((key, _) =>
        {
            if (key == "packets.sendToServer")
                bot!.Stop();
            return Chair;
        });
        bot = game.Bot();

        Assert.ThrowsAny<OperationCanceledException>(() => bot.House.EnsureToBank(7));
        Assert.Single(game.Calls, call => call["op"]?.ToString() == "sendToServer");
        Assert.False(bot.House.EnsureToBank(7));
    }

    [Fact]
    public void Inventory_categories_block_class_deposits_before_sending()
    {
        var game = new Offline((key, _) => key == "skua.hasInventoryCategories:"
            ? true
            : """[{"ItemID":5,"sName":"Mage","sType":"Class"}]""");

        Assert.False(game.Bot().House.EnsureToBank(5));
        Assert.Equal(2, game.Calls.Count);
    }

    [Fact]
    public void Free_house_space_uses_the_slot_limit_and_count()
    {
        var game = new Offline(answers: new()
        {
            ["flash.getGameObject:world.myAvatar.objData.iHouseSlots"] = 20,
            ["flash.getGameObject:world.myAvatar.houseitems.length"] = 7,
        });
        Assert.Equal(13, game.Bot().House.FreeSlots);
        Assert.Equal(2, game.Calls.Count);
    }
}
